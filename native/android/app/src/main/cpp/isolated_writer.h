// One LiteRT-LM request on the CPU. No JNI here, so a host test can link it
// against a fake C API.
#pragma once

#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstring>
#include <memory>
#include <optional>
#include <string>
#include <utility>

#include "conversation.h"
#include "engine.h"

static_assert(LITERT_LM_C_API_VERSION_MAJOR == 1 && LITERT_LM_C_API_VERSION_MINOR >= 2,
              "Spoke needs the LiteRT-LM C API 1.2");

namespace spoke {

// Input and output share this window.
constexpr int kContextTokens = 4096;
constexpr int kThreads = 4;
constexpr size_t kInputBytes = 1 << 20;
constexpr size_t kOutputBytes = 1 << 20;

class Descriptor {
 public:
  explicit Descriptor(int fd) : fd_(fd) {}
  ~Descriptor() {
    if (fd_ >= 0) close(fd_);
  }
  Descriptor(const Descriptor&) = delete;
  Descriptor& operator=(const Descriptor&) = delete;
  int get() const { return fd_; }
  int release() { return std::exchange(fd_, -1); }

 private:
  int fd_;
};

template <typename T, void (*Delete)(T*)>
struct Deleter {
  void operator()(T* value) const { Delete(value); }
};
template <typename T, void (*Delete)(T*)>
using Handle = std::unique_ptr<T, Deleter<T, Delete>>;

inline bool ok(LiteRtLmStatusCode status) { return status == kLiteRtLmStatusOk; }

// A regular file that cannot be written through this descriptor and has the
// .litertlm signature. The library checks everything else.
inline bool usableModel(int fd) {
  struct stat info {};
  if (fd < 0 || fstat(fd, &info) != 0 || !S_ISREG(info.st_mode)) return false;
  const int flags = fcntl(fd, F_GETFL);
  if (flags < 0 || (flags & O_ACCMODE) != O_RDONLY) return false;
  char magic[8];
  ssize_t count;
  do {
    count = pread(fd, magic, sizeof magic, 0);
  } while (count < 0 && errno == EINTR);
  return count == sizeof magic && memcmp(magic, "LITERTLM", sizeof magic) == 0;
}

// Some compact Qwen conversions supply turn delimiters for the user and
// assistant but omit them for the system. Check the vocabulary before using
// ChatML. Other model families keep their own template.
inline bool token(LiteRtLmEngine* engine, const char* marker, int id) {
  LiteRtLmTokenizeResult* raw = nullptr;
  const auto status = litert_lm_engine_tokenize(engine, marker, &raw);
  Handle<LiteRtLmTokenizeResult, litert_lm_tokenize_result_delete> tokens(raw);
  const int* ids = nullptr;
  size_t count = 0;
  return ok(status) && tokens &&
         ok(litert_lm_tokenize_result_get_num_tokens(tokens.get(), &count)) && count == 1 &&
         ok(litert_lm_tokenize_result_get_tokens(tokens.get(), &ids)) && ids && ids[0] == id;
}

constexpr char kChatML[] =
    "{% for m in messages %}{{ '<|im_start|>' + m.role + '\n' }}"
    "{% for part in m.content %}{{ part.text }}{% endfor %}"
    "{{ '<|im_end|>\n' }}{% endfor %}"
    "{% if add_generation_prompt %}{{ '<|im_start|>assistant\n<think>\n\n</think>\n\n' }}{% endif %}";

// Takes ownership of fd in every case. `messages` is the JSON array before the
// request and `message` the JSON object of the request. Returns the JSON
// response unchecked, or nothing. Never logs.
inline std::optional<std::string> generate(int fd, const std::string& messages,
                                           const std::string& message, bool usePrefill64 = false) {
  Descriptor model(fd);
  int major = 0, minor = 0, patch = 0;
  if (!ok(litert_lm_get_api_version(&major, &minor, &patch)) ||
      major != LITERT_LM_C_API_VERSION_MAJOR || minor < LITERT_LM_C_API_VERSION_MINOR) {
    return std::nullopt;
  }
  // Errors of the library can quote the input.
  if (!ok(litert_lm_set_min_log_level(kLiteRtLmLogSeveritySilent))) return std::nullopt;
  for (const std::string* text : {&messages, &message}) {
    if (text->empty() || text->size() > kInputBytes || text->find('\0') != std::string::npos) {
      return std::nullopt;
    }
  }
  if (!usableModel(model.get())) return std::nullopt;

  // Declared in this order so that children are deleted before their engine.
  LiteRtLmEngineSettings* rawSettings = nullptr;
  // The library owns the descriptor from here on, also if this fails.
  LiteRtLmStatusCode status = litert_lm_engine_settings_create_from_raw_file_descriptor(
      model.release(), "cpu", nullptr, nullptr, &rawSettings);
  Handle<LiteRtLmEngineSettings, litert_lm_engine_settings_delete> settings(rawSettings);
  if (!ok(status) || !settings) return std::nullopt;
  const long cores = sysconf(_SC_NPROCESSORS_ONLN);
  const int threads = static_cast<int>(std::clamp(cores, 1L, static_cast<long>(kThreads)));
  if (!ok(litert_lm_engine_settings_set_cache_dir(settings.get(), ":nocache")) ||
      !ok(litert_lm_engine_settings_set_max_num_tokens(settings.get(), kContextTokens)) ||
      !ok(litert_lm_engine_settings_set_num_threads(settings.get(), threads))) {
    return std::nullopt;
  }

  // This export otherwise compiles six prefill graphs, including a
  // 1,024-token graph. A 64-token chunk limits scratch space without
  // shortening the prompt or dropping part of the conversation.
  if (usePrefill64) {
    const char* const signatures[] = {"prefill_64", "decode"};
    if (!ok(litert_lm_engine_settings_set_selected_signatures(settings.get(), signatures, 2))) {
      return std::nullopt;
    }
  }

  LiteRtLmEngine* rawEngine = nullptr;
  status = litert_lm_engine_create(settings.get(), &rawEngine);
  Handle<LiteRtLmEngine, litert_lm_engine_delete> engine(rawEngine);
  if (!ok(status) || !engine) return std::nullopt;

  LiteRtLmThinkingConfig* rawThinking = nullptr;
  status = litert_lm_thinking_config_create(&rawThinking);
  Handle<LiteRtLmThinkingConfig, litert_lm_thinking_config_delete> thinking(rawThinking);
  if (!ok(status) || !thinking ||
      !ok(litert_lm_thinking_config_set_enable_thinking(thinking.get(), false))) {
    return std::nullopt;
  }

  LiteRtLmSessionConfig* rawSession = nullptr;
  status = litert_lm_session_config_create(&rawSession);
  Handle<LiteRtLmSessionConfig, litert_lm_session_config_delete> session(rawSession);
  if (!ok(status) || !session ||
      !ok(litert_lm_session_config_set_max_output_tokens(session.get(), kContextTokens))) {
    return std::nullopt;
  }
  const bool qwen = token(engine.get(), "<|im_start|>", 151644) &&
                    token(engine.get(), "<|im_end|>", 151645) &&
                    token(engine.get(), "<think>", 151667) &&
                    token(engine.get(), "</think>", 151668);
  LiteRtLmConversationConfig* rawConfig = nullptr;
  status = litert_lm_conversation_config_create(&rawConfig);
  Handle<LiteRtLmConversationConfig, litert_lm_conversation_config_delete> config(rawConfig);
  if (!ok(status) || !config ||
      !ok(litert_lm_conversation_config_set_session_config(config.get(), session.get())) ||
      (qwen && !ok(litert_lm_conversation_config_set_prompt_template(config.get(), kChatML))) ||
      !ok(litert_lm_conversation_config_set_messages(config.get(), messages.c_str())) ||
      !ok(litert_lm_conversation_config_set_thinking_config(config.get(), thinking.get()))) {
    return std::nullopt;
  }

  LiteRtLmConversationOptionalArgs* rawArgs = nullptr;
  status = litert_lm_conversation_optional_args_create(&rawArgs);
  Handle<LiteRtLmConversationOptionalArgs, litert_lm_conversation_optional_args_delete> args(rawArgs);
  // The library reports "stop" both for a finished answer and for one cut off
  // by the output limit. Only a full context is reported as "max_tokens". With
  // the whole window as the limit, the context always runs out first, because
  // the input uses part of it.
  if (!ok(status) || !args ||
      !ok(litert_lm_conversation_optional_args_set_max_output_tokens(args.get(), kContextTokens))) {
    return std::nullopt;
  }

  LiteRtLmConversation* rawConversation = nullptr;
  status = litert_lm_conversation_create(engine.get(), config.get(), &rawConversation);
  Handle<LiteRtLmConversation, litert_lm_conversation_delete> conversation(rawConversation);
  if (!ok(status) || !conversation) return std::nullopt;

  LiteRtLmJsonResponse* rawResponse = nullptr;
  status = litert_lm_conversation_send_message(conversation.get(), message.c_str(), nullptr,
                                               args.get(), &rawResponse);
  Handle<LiteRtLmJsonResponse, litert_lm_json_response_delete> response(rawResponse);
  if (!ok(status) || !response) return std::nullopt;

  size_t used = 0;
  if (!ok(litert_lm_conversation_get_token_count(conversation.get(), &used)) ||
      used == 0 || used >= kContextTokens) return std::nullopt;
  const char* text = nullptr;
  if (!ok(litert_lm_json_response_get_string(response.get(), &text)) || !text) return std::nullopt;
  const size_t size = strnlen(text, kOutputBytes + 1);
  if (size == 0 || size > kOutputBytes) return std::nullopt;
  return std::string(text, size);
}

}  // namespace spoke
