package org.spoke.mail

import java.time.Instant
import kotlin.coroutines.Continuation
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.coroutines.suspendCoroutine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

private const val PREPARED = "Thank you for the quote of USD 650. Could you confirm what it includes?"
private fun JsonObject.text(name: String) = getValue(name).jsonPrimitive.content

/**
 * The engine's writing commands in memory, as crates/core/src/assistant.rs answers them.
 * Mail, drafts and everything else come from the shared fake.
 */
private class WritingBridge(private val fake: FakeEngine) : Bridge by fake {
    private class Made(val key: ThreadKey, val answers: String, val proposal: Proposal)
    private val codec = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }
    private val made = mutableListOf<Made>()
    private val closed = mutableSetOf<String>()
    private var ids = 0

    val calls = mutableListOf<JsonObject>()
    /** Error codes to answer with instead, by operation. */
    val failures = mutableMapOf<String, String>()
    val preparation = mutableMapOf<String, Preparation>()
    val styles = mutableMapOf<String, List<StyleProfile>>()
    /** What any described search is taken to mean. */
    var understood = SearchFilters("Maya", unread = true, text = "quote")
    /** The account that settings come from, if it is not the one that was asked. */
    var impostor: String? = null

    fun asked(op: String) = calls.filter { it.text("op") == op }

    override fun call(handle: Long, requestId: Long, json: String): String {
        val request = Json.parseToJsonElement(json).jsonObject
        calls += request
        return try {
            failures[request.text("op")]?.let { throw MailError(it) }
            val data = answer(request) ?: return fake.call(handle, requestId, json)
            buildJsonObject { put("ok", true); put("data", data) }.toString()
        } catch (e: MailError) { buildJsonObject { put("ok", false); put("error", e.code) }.toString() }
    }

    private fun waiting(request: JsonObject) = made.find { it.proposal.proposalId == request.text("proposalId") }
        ?.also { made -= it; closed += it.answers } ?: throw MailError("unavailable")

    /** Null for anything that has nothing to do with writing. */
    private fun answer(request: JsonObject): JsonElement? {
        val id = request["accountId"]?.jsonPrimitive?.content.orEmpty()
        return when (request.text("op")) {
            "getAI" -> buildJsonObject {
                put("accountId", impostor ?: id); put("route", "local")
                put("predraft", codec.encodeToJsonElement(preparation[id] ?: Preparation()))
            }
            "setPredraft" -> { preparation[id] = codec.decodeFromJsonElement<Preparation>(request); JsonNull }
            "getStyle" -> styles[id].orEmpty().let { all ->
                if (all.isEmpty()) JsonNull
                else JsonObject(codec.encodeToJsonElement(all.last()).jsonObject + ("profiles" to codec.encodeToJsonElement(all)))
            }
            "style" -> {
                val examples = request.getValue("messageIds").jsonArray.map { Greeting.hi }
                val profile = StyleProfile(id, request["recipient"]?.jsonPrimitive?.contentOrNull, Greeting.hi, true, examples)
                styles[id] = styles[id].orEmpty().filter { it.recipient != profile.recipient } + profile
                codec.encodeToJsonElement(profile)
            }
            "editStyle" -> {
                val wanted = codec.decodeFromJsonElement<StyleProfile>(request.getValue("profile"))
                val saved = styles[id].orEmpty().find { it.recipient == wanted.recipient } ?: throw MailError("unavailable")
                val next = saved.copy(greeting = wanted.greeting, paragraphBreak = wanted.paragraphBreak)
                styles[id] = styles.getValue(id).map { if (it == saved) next else it }
                codec.encodeToJsonElement(next)
            }
            "clearStyle" -> { styles -= id; made.removeAll { it.key.accountId == id }; JsonNull }
            "predraft" -> {
                val key = ThreadKey(id, request.text("threadId"))
                val wanted = preparation[id] ?: Preparation()
                val latest = fake.thread(key).last()
                if (!wanted.enabled || wanted.paused || !latest.unread || latest.id in closed) throw MailError("unavailable")
                val ready = made.find { it.answers == latest.id && fake.now() < it.proposal.expiresAt }
                    ?: Made(key, latest.id, Proposal("prepared-${++ids}", PREPARED, listOf(latest.id), 0, fake.now() + 900)).also { made += it }
                codec.encodeToJsonElement(ready.proposal)
            }
            "applySuggestion" -> {
                val draft = codec.decodeFromJsonElement<Draft>(request.getValue("draft"))
                val reply = waiting(request)
                if (draft.key != reply.key || fake.thread(reply.key).last().id != reply.answers) throw MailError("conflict")
                val used = draft.copy(body = BodyParts(draft.body).with(reply.proposal.message), revision = draft.revision + 1)
                fake.drafts[used.id] = used
                codec.encodeToJsonElement(used)
            }
            "cancelSuggestion" -> { waiting(request); JsonNull }
            "searchFilters" -> codec.encodeToJsonElement(understood)
            else -> null
        }
    }
}

/** Synthetic mail only. Nothing here shows a screen, so nothing depends on where the app puts one. */
@OptIn(ExperimentalCoroutinesApi::class)
class WritingTest {
    private class Fixture(scope: TestScope) {
        val host = scope.testHost()
        val fake = host.fake.install()
        val bridge = WritingBridge(fake)
        val engine = Engine(bridge, 1, StandardTestDispatcher(scope.testScheduler))
        val notices = mutableListOf<String>()
        val opened = mutableListOf<Draft>()
        val writing = Writing(host, engine, host.scope, { id -> fake.accounts.find { it.id == id } },
            { notices += it.text }) { draft, _ -> opened += draft }
        val work = fake.accounts.first { it.id == "work" }
        /** The one sample message that this account sent. */
        val sent = fake.messages.first { it.id == "w4" }
    }
    private val quote = ThreadKey("work", "quote")

    private fun TestScope.page(f: Fixture): WritingPreferences {
        f.writing.show(f.work)
        return checkNotNull(f.writing.page).also { it.load(); runCurrent() }
    }
    private fun TestScope.prepare(f: Fixture, key: ThreadKey = quote, shown: List<Message> = f.fake.thread(key)): PreparedReply? {
        backgroundScope.launch { f.writing.prepare(key, shown) }
        runCurrent()
        return f.writing.reply(key)
    }
    /** A prepared reply to the sample quote, in an account that asked for them. */
    private fun TestScope.ready(f: Fixture): PreparedReply {
        f.bridge.preparation["work"] = Preparation(enabled = true, dailyLimit = 10)
        return checkNotNull(prepare(f))
    }
    private suspend fun Fixture.refusal(ask: suspend Engine.() -> Unit) = try { engine.ask(); null } catch (e: MailError) { e.code }

    // Engine

    @Test fun requestsCarryExactlyWhatTheEngineExpects() = runTest {
        val f = Fixture(this)
        suspend fun check(expected: String, ask: suspend Engine.() -> Unit) {
            f.bridge.calls.clear()
            // Only the request matters here.
            f.refusal(ask)
            assertEquals(Json.parseToJsonElement("""{"accountId":"work",$expected}"""), f.bridge.calls.single())
        }
        check(""""op":"getAI"""") { preparation("work") }
        check(""""op":"setPredraft","enabled":true,"paused":false,"dailyLimit":10,"excludedSenders":["paper.example"]""") {
            setPreparation("work", Preparation(true, false, 10, listOf("paper.example"), day = 3, used = 2))
        }
        check(""""op":"getStyle"""") { styles("work") }
        check(""""op":"style","messageIds":["w4"],"recipient":null,"consent":true""") { learnStyle("work", listOf("w4")) }
        check(""""op":"style","messageIds":["w4"],"recipient":"a@b.example","consent":true""") { learnStyle("work", listOf("w4"), "a@b.example") }
        check(""""op":"editStyle","profile":{"accountId":"work","recipient":"a@b.example","greeting":"hey","paragraphBreak":false,"examples":["hi","none"]}""") {
            editStyle(StyleProfile("work", "a@b.example", Greeting.hey, false, listOf(Greeting.hi, Greeting.none)))
        }
        check(""""op":"clearStyle"""") { eraseStyles("work") }
        check(""""op":"predraft","threadId":"quote"""") { prepareReply(quote) }
        check(""""op":"searchFilters","text":"unread from maya"""") { readSearch("work", "unread from maya") }
    }

    @Test fun answersAboutAnotherAccountAreRefused() = runTest {
        val f = Fixture(this)
        f.bridge.impostor = "personal"
        f.bridge.styles["work"] = listOf(StyleProfile("personal", null, Greeting.hi, true, listOf(Greeting.hi)))
        assertEquals("wrongAccount", f.refusal { preparation("work") })
        assertEquals("wrongAccount", f.refusal { styles("work") })
    }

    // Preferences

    @Test fun quickChangesAllCountAndStayInTheirAccount() = runTest {
        val f = Fixture(this)
        val page = page(f)
        page.prepare { copy(enabled = true, dailyLimit = 10) }
        page.prepare { copy(excludedSenders = excludedSenders + "paper.example") }
        page.prepare { copy(paused = true) }
        runCurrent()
        assertEquals(mapOf("work" to Preparation(true, true, 10, listOf("paper.example"))), f.bridge.preparation)
        assertEquals(f.bridge.preparation["work"], page.preparation)
        assertTrue(f.notices.isEmpty())
    }

    @Test fun refusedChangeIsExplainedAndWhatIsStoredStaysOnScreen() = runTest {
        val f = Fixture(this)
        val page = page(f)
        f.bridge.failures["setPredraft"] = "denied"
        page.prepare { copy(enabled = true) }; runCurrent()
        // The general text for this code would send people to sign in again.
        assertEquals(listOf("Suggestions are off for this account."), f.notices)
        assertEquals(Preparation(), page.preparation)
        f.bridge.failures["getAI"] = "storage"
        page.load(); runCurrent()
        assertEquals("storage", page.problem)
        f.bridge.failures.clear()
        page.load(); runCurrent()
        assertNull(page.problem)
    }

    @Test fun dailyCountEndsAtMidnightUtc() {
        val full = Preparation(enabled = true, dailyLimit = 5, day = NOW / 86_400, used = 5)
        assertEquals(5, full.usedToday(NOW))
        assertEquals(Instant.parse("2026-12-16T00:00:00Z").epochSecond, full.renews(NOW))
        assertEquals(0, full.usedToday(full.renews(NOW)))
        assertEquals(0, Preparation().usedToday(NOW))
    }

    // Style

    @Test fun onlyMailThatThePersonSentCanBeAnExample() = runTest {
        val f = Fixture(this)
        assertEquals(listOf("w4"), f.fake.messages.mapNotNull { it.example(f.work) }.map { it.message.id })
        val sent = f.sent
        assertEquals("courier@port.example", sent.example(f.work)?.person)
        assertNull(sent.copy(cc = listOf("lena@northwind.example")).example(f.work)?.person)
        assertNull(sent.copy(to = listOf("a@b.example", "c@d.example")).example(f.work)?.person)
        // Gmail marks sent mail with a label, and an alias is as much the person as the main address.
        assertNotNull(sent.copy(from = "Studio <studio@northwind.example>", folder = "archive", labels = listOf("SENT")).example(f.work))
        val answer = "Hi Maya,\n\nYes, please.\n\n-- \nBest,\nAlex Chen\n\nOn Tuesday Maya wrote:\n> Shall I?"
        assertEquals("Hi Maya,\n\nYes, please.", sent.copy(body = answer).example(f.work)?.text)
        val others = listOf(sent.copy(from = "maya@paper.example"), sent.copy(folder = "inbox"), sent.copy(accountId = "personal"),
            sent.copy(body = "> Only a quote"), sent.copy(body = "\n-- \nBest,\nAlex Chen"))
        assertEquals(emptyList<SentExample>(), others.mapNotNull { it.example(f.work) })
    }

    @Test fun styleIsLearnedOnlyFromWhatWasChosen() = runTest {
        val f = Fixture(this)
        f.fake.deliver(f.sent.copy(id = "w6", threadId = "proofs", to = listOf("maya@paper.example"), body = "Hi Maya, thanks.", at = f.sent.at + 60))
        val page = page(f)
        page.choose(); runCurrent()
        val picker = checkNotNull(page.picker)
        assertEquals(listOf("w6", "w4"), picker.examples.map { it.message.id })
        assertTrue(f.bridge.asked("style").isEmpty())
        picker.examples.forEach(picker::toggle)
        assertNull(picker.person)
        picker.toggle(picker.examples.first())
        assertEquals("courier@port.example", picker.person)

        f.bridge.failures["style"] = "unavailable"
        page.learn(null); runCurrent()
        assertSame(picker, page.picker)
        assertEquals(setOf("w4"), picker.selected)

        f.bridge.failures.clear()
        page.learn(picker.person); runCurrent()
        assertNull(page.picker)
        assertEquals(JsonArray(listOf(JsonPrimitive("w4"))), f.bridge.asked("style").last()["messageIds"])
        assertEquals(listOf("courier@port.example"), page.styles.map { it.recipient })
    }

    @Test fun choosingStopsAtTheEnginesLimit() = runTest {
        val f = Fixture(this)
        repeat(60) { f.fake.messages += f.sent.copy(id = "s$it", threadId = "s$it", at = f.sent.at - it) }
        val page = page(f)
        page.choose(); runCurrent()
        val picker = checkNotNull(page.picker)
        assertEquals(20, picker.examples.size)
        repeat(3) { picker.load(); runCurrent() }
        assertEquals(61, picker.examples.size)
        assertFalse(picker.more)
        picker.examples.forEach(picker::toggle)
        assertEquals(ExamplePicker.LIMIT, picker.selected.size)
        assertTrue(f.writing.page?.back() == true && page.picker == null)
    }

    @Test fun correctionKeepsExamplesAndErasingKeepsOtherAccounts() = runTest {
        val f = Fixture(this)
        for (id in listOf("work", "personal")) f.bridge.styles[id] = listOf(StyleProfile(id, null, Greeting.hi, true, listOf(Greeting.hi, Greeting.none)))
        val page = page(f)
        page.correct(page.styles.single(), Greeting.hey, false); runCurrent()
        assertEquals(StyleProfile("work", null, Greeting.hey, false, listOf(Greeting.hi, Greeting.none)), page.styles.single())
        page.erase(); runCurrent()
        assertTrue(page.styles.isEmpty())
        assertEquals(setOf("personal"), f.bridge.styles.keys)
    }

    // Prepared replies

    @Test fun preparedReplyBecomesADraftOfItsOwnThreadAndNoOtherChanges() = runTest {
        val f = Fixture(this)
        val mine = f.engine.save(f.engine.compose("work", Mode.reply, "launch").copy(body = "Keep me", revision = 1))
        val reply = ready(f)
        assertEquals(PREPARED, reply.review.text)
        assertEquals(listOf("q2"), reply.review.sources.map { it.id })
        assertEquals(setOf(mine.id), f.fake.drafts.keys)
        // A second tap must not write a second draft.
        f.writing.use(reply); f.writing.use(reply); runCurrent()
        val draft = f.opened.single()
        assertEquals(JsonPrimitive(-1L), f.bridge.asked("applySuggestion").single()["expectedRevision"])
        assertEquals(quote, draft.key)
        assertEquals("maya@paper.example", draft.to)
        assertTrue(draft.body.startsWith("$PREPARED\n\n-- \n"))
        assertEquals(mapOf(mine.id to mine, draft.id to draft), f.fake.drafts)
        assertNull(f.writing.reply(quote))
        assertFalse(f.writing.using)
    }

    @Test fun replyNeverAppearsInAnotherThreadOrAccount() = runTest {
        val f = Fixture(this)
        ready(f)
        assertNull(f.writing.reply(ThreadKey("personal", "quote")))
        assertNull(f.writing.reply(ThreadKey("work", "launch")))
        // The mail of the thread before can still be on screen.
        val before = f.bridge.asked("predraft").size
        assertNull(prepare(f, ThreadKey("work", "launch"), f.fake.thread(quote)))
        assertEquals(before, f.bridge.asked("predraft").size)
    }

    @Test fun replyThatNoLongerFitsCreatesNoDraft() = runTest {
        val f = Fixture(this)
        val reply = ready(f)
        f.fake.deliver(f.fake.thread(quote).last().copy(id = "q3", body = "One more thing.", at = NOW))
        f.writing.use(reply); runCurrent()
        assertTrue(f.opened.isEmpty() && f.fake.drafts.isEmpty())
        assertNull(f.writing.reply(quote))
        assertEquals(listOf("This reply is out of date. No draft was created."), f.notices)
        val source = f.fake.operations("compose").single().getValue("expectedSource").jsonObject
        assertEquals(JsonPrimitive("q2"), source["id"])
    }

    @Test fun replyToTwoOwnAddressesAsksWhichOneAnswers() = runTest {
        val f = Fixture(this)
        f.fake.deliver(f.fake.thread(quote).last().copy(to = f.work.addresses))
        val reply = ready(f)
        f.writing.use(reply); runCurrent()
        assertSame(reply, f.writing.asking)
        assertTrue(f.opened.isEmpty())
        f.writing.use(reply, "studio@northwind.example"); runCurrent()
        assertNull(f.writing.asking)
        assertEquals("studio@northwind.example", f.fake.operations("compose").last().text("sender"))
        assertEquals(quote, f.opened.single().key)
    }

    @Test fun preparedGmailReplyOffersVerifiedReceivingAddressesOnly() = runTest {
        val f = Fixture(this)
        val alternate = "prints@press.example"
        val gmail = f.work.copy(provider = Provider.gmail, sample = false)
        f.fake.accounts[f.fake.accounts.indexOf(f.work)] = gmail
        f.fake.gmailAlternates["work"] = listOf(alternate, "other@press.example")
        f.fake.deliver(f.fake.thread(quote).last().copy(to = listOf(gmail.email), cc = listOf(alternate)))
        val reply = ready(f)
        f.writing.use(reply); runCurrent()
        assertSame(reply, f.writing.asking)
        assertEquals(listOf(gmail.email, alternate), reply.senders)
        assertTrue(f.bridge.asked("applySuggestion").isEmpty())
        f.writing.use(reply, alternate); runCurrent()
        assertEquals(alternate, f.engine.identity(f.opened.single()))
        assertEquals(quote, f.opened.single().key)
        assertTrue(f.fake.operations("queue").isEmpty())
    }

    @Test fun dismissedReplyStaysUntilTheEngineKnowsAndDoesNotReturn() = runTest {
        val f = Fixture(this)
        val reply = ready(f)
        f.bridge.failures["cancelSuggestion"] = "storage"
        f.writing.dismiss(reply); runCurrent()
        assertSame(reply, f.writing.reply(quote))
        f.bridge.failures.clear()
        f.writing.dismiss(reply); runCurrent()
        assertNull(f.writing.reply(quote))
        assertNull(prepare(f))
        assertTrue(f.fake.drafts.isEmpty())
    }

    @Test fun leavingTheThreadEndsRenewalAndClearsTheSenderChoice() = runTest {
        val f = Fixture(this)
        f.bridge.preparation["work"] = Preparation(enabled = true, dailyLimit = 10)
        val view = backgroundScope.launch { f.writing.prepare(quote, f.fake.thread(quote)) }
        runCurrent()
        val reply = checkNotNull(f.writing.reply(quote))
        f.writing.asking = reply
        view.cancel()
        runCurrent()
        assertNull(f.writing.reply(quote))
        assertNull(f.writing.asking)
        advanceTimeBy(900_001)
        assertEquals(1, f.bridge.asked("predraft").size)
        assertTrue(f.fake.drafts.isEmpty())
    }

    @Test fun expiredReplyIsReplacedAndAPauseEndsThemSilently() = runTest {
        val f = Fixture(this)
        val first = ready(f)
        advanceTimeBy(900_000); runCurrent()
        val next = checkNotNull(f.writing.reply(quote))
        assertNotEquals(first.review.proposal.proposalId, next.review.proposal.proposalId)
        f.bridge.preparation["work"] = Preparation(enabled = true, paused = true, dailyLimit = 10)
        advanceTimeBy(900_000); runCurrent()
        assertNull(f.writing.reply(quote))
        assertTrue(f.notices.isEmpty())
    }

    // Search

    @Test fun describedSearchIsCorrectedBeforeItRuns() = runTest {
        val f = Fixture(this)
        val search = f.writing.search
        search.describe("Unread mail from Maya, about the quote?")
        search.read("work"); runCurrent()
        assertEquals("Unread mail from Maya about the quote", f.bridge.asked("searchFilters").single().text("text"))
        assertEquals(f.bridge.understood, search.filters)
        // An answer that comes after a correction is too late.
        search.read("work")
        search.correct { copy(from = "Maya Patel", unread = false) }
        runCurrent()
        assertEquals("from:\"Maya Patel\" quote", search.take())
        assertNull(search.filters)
        assertTrue(search.words.isEmpty() && f.bridge.asked("list").isEmpty())

        f.bridge.failures["searchFilters"] = "denied"
        search.describe("quote")
        search.read("personal"); runCurrent()
        assertEquals("Suggestions are off for this account.", search.problem)
    }

    @Test fun oldSearchAnswersCannotReplaceNewerWordsOrCorrections() = runTest {
        // These callbacks can finish after cancellation, just like a native call.
        val pending = mutableListOf<Continuation<SearchFilters>>()
        val search = SearchDescription(this) { _, _ -> suspendCoroutine { pending.add(it) } }
        val maya = SearchFilters("maya", unread = true)
        val lee = SearchFilters("lee", starred = true)
        fun request() { search.read("work"); runCurrent() }
        search.describe("unread from maya")
        request()
        search.describe("starred from lee")
        request()
        search.describe("unread from maya")
        request()
        pending[2].resume(maya)
        pending[1].resume(lee)
        pending[0].resumeWithException(MailError("denied"))
        runCurrent()
        assertEquals(maya, search.filters)
        assertNull(search.problem)

        request()
        search.correct { copy(from = "maya patel") }
        pending[3].resumeWithException(MailError("denied"))
        runCurrent()
        assertNull(search.problem)
        assertEquals("from:\"maya patel\" is:unread", search.take())
        assertTrue(search.words.isEmpty())
    }

    @Test fun disablingSuggestionsOrSubmittingEndsPendingSearches() = runTest {
        val pending = mutableListOf<Continuation<SearchFilters>>()
        val search = SearchDescription(this) { _, _ -> suspendCoroutine { pending.add(it) } }
        val first = SearchFilters(text = "quote")
        search.describe("quote")
        search.read("work"); runCurrent()
        pending.single().resume(first); runCurrent()
        search.disabled("personal")
        assertEquals(first, search.filters)
        search.read("work"); runCurrent()
        assertEquals(first.query, search.take())
        pending[1].resumeWithException(MailError("denied")); runCurrent()
        assertNull(search.problem)
        assertNull(search.filters)

        search.describe("quote")
        search.read("work"); runCurrent()
        search.disabled("work")
        pending.last().resume(first); runCurrent()
        assertNull(search.filters)
        assertTrue(search.words.isEmpty())
    }

    @Test fun failedSearchHidesAnEarlierAnswerAndEditingClearsTheError() = runTest {
        val f = Fixture(this)
        val search = f.writing.search
        search.describe("quote")
        search.read("work"); runCurrent()
        assertNotNull(search.filters)
        f.bridge.failures["searchFilters"] = "denied"
        search.read("work"); runCurrent()
        assertNull(search.filters)
        assertNotNull(search.problem)
        search.describe("different")
        assertNull(search.problem)
        assertTrue(search.take().isEmpty())
    }

    @Test fun queryKeepsToWhatTheEngineAccepts() {
        assertEquals("from:maya@paper.example is:unread is:starred has:attachment print quote",
            SearchFilters("maya@paper.example", unread = true, starred = true, hasAttachment = true, text = " print – quote ").query)
        assertEquals("from:\"Maya Patel\"", SearchFilters(" Maya  \"Patel\" ").query)
        assertEquals("\"print run\" after:2026-12-01", SearchFilters(text = "\"print run\" after:2026-12-01").query)
        assertEquals("", SearchFilters("\"", text = "? -").query)
    }
}
