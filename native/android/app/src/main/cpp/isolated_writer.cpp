#include "isolated_writer.h"

#include <jni.h>

namespace {

// Bytes, because JNI strings use modified UTF-8.
std::optional<std::string> read(JNIEnv* env, jbyteArray array) {
  if (!array) return std::nullopt;
  const jsize size = env->GetArrayLength(array);
  if (size <= 0 || static_cast<size_t>(size) > spoke::kInputBytes) return std::nullopt;
  std::string text(static_cast<size_t>(size), '\0');
  env->GetByteArrayRegion(array, 0, size, reinterpret_cast<jbyte*>(text.data()));
  if (env->ExceptionCheck()) return std::nullopt;
  return text;
}

}  // namespace

extern "C" JNIEXPORT jbyteArray JNICALL Java_org_spoke_mail_IsolatedWriterNative_generate(
    JNIEnv* env, jobject, jint fd, jboolean usePrefill64, jbyteArray messages, jbyteArray message) {
  spoke::Descriptor model(fd);
  const auto before = read(env, messages);
  if (!before) return nullptr;
  const auto request = read(env, message);
  if (!request) return nullptr;
  const auto response = spoke::generate(model.release(), *before, *request, usePrefill64 == JNI_TRUE);
  if (!response) return nullptr;
  const auto size = static_cast<jsize>(response->size());
  jbyteArray result = env->NewByteArray(size);
  if (!result) return nullptr;
  env->SetByteArrayRegion(result, 0, size, reinterpret_cast<const jbyte*>(response->data()));
  return result;
}
