package io.intelligence.orbit

import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test
import java.util.Base64

class WorkspaceActionsTest {
    @Test fun descriptionCountsUnicodeScalarsWithoutSplittingEmoji() {
        val note = "🌏".repeat(2048)
        val file = CaptureFile.sharedText(" ")
        assertEquals(note, file.arguments("id", note).getString("description"))
        assertThrows(IllegalArgumentException::class.java) { file.arguments("id", note + "x") }
    }

    @Test fun capturePreservesBytesAndRequestIdWithinTheUploadLimit() {
        val original = ByteArray(CAPTURE_LIMIT) { (it % 251).toByte() }
        val file = CaptureFile.read("voice.m4a", "audio/mp4", original.inputStream())
        val id = "685714b50dc147809aa81645d1048ca6"
        repeat(2) {
            val request = file.arguments(id, "  회의  ")
            assertEquals(id, request.getString("request_id"))
            assertEquals("voice.m4a", request.getString("name"))
            assertEquals("audio/mp4", request.getString("mime"))
            assertEquals("회의", request.getString("description"))
            assertArrayEquals(original, Base64.getDecoder().decode(request.getString("data")))
        }
        assertThrows(IllegalArgumentException::class.java) { file.arguments(id, "   ") }
    }

    @Test fun captureRejectsEmptyAndOversizeStreams() {
        val oversized = assertThrows(InvalidCapture::class.java) {
            CaptureFile.read("large.bin", "application/octet-stream", ByteArray(CAPTURE_LIMIT + 1).inputStream())
        }
        assertTrue(oversized.tooLarge)
        val empty = assertThrows(InvalidCapture::class.java) {
            CaptureFile.read("empty.txt", "text/plain", byteArrayOf().inputStream())
        }
        assertFalse(empty.tooLarge)
        val text = CaptureFile.sharedText("자료")
        assertFalse(text.requiresDescription)
        assertTrue(CaptureFile.sharedText("  \n").requiresDescription)
        assertArrayEquals("자료".toByteArray(), Base64.getDecoder().decode(text.arguments(requestID(), "").getString("data")))
    }

    @Test fun graphAdvanceUsesActualEdgesAndStopsAtTheLastPage() {
        val edge = obj("subject" to "처음", "object" to "다음", "predicate" to "연결")
        val reply = obj("names" to JSONArray(listOf("처음", "다음")), "node" to "처음",
            "links" to 3, "edges" to JSONArray(listOf(edge)), "generation" to "c".repeat(64))
        val first = GraphPage.from(reply, 0)
        assertEquals(listOf(GraphEdge("처음", "연결", "다음")), first.edges)
        val next = requireNotNull(first.requestNext("처"))
        assertEquals(1, next.getInt("offset"))
        assertEquals("c".repeat(64), next.getString("generation"))
        assertEquals("처음", next.getString("node"))
        assertEquals("처", next.getString("filter"))
        assertNull(GraphPage.from(reply, 2).requestNext("처"))
        assertNull(GraphPage.from(reply.put("edges", JSONArray()).put("node", Obj.NULL), 0).node)
        assertNull(GraphPage.from(reply, 0).nextOffset)
    }

    @Test fun activityRespectsHiddenApprovalsAndChatDisplaysSourcesOnlyWhenSupplied() {
        val activity = WorkspaceActivity.from(obj("goals" to obj("g" to JSONArray(listOf("running", 2))),
            "approvals" to null, "notify" to true))
        assertNull(activity.approvals)
        assertFalse(activity.pendingIncomplete)
        val partial = WorkspaceActivity.from(obj("goals" to Obj(), "approvals" to 0,
            "notify" to true, "pending_incomplete" to true))
        assertTrue(partial.pendingIncomplete)
        assertEquals(0, partial.approvals)
        assertTrue(activity.notify)
        assertEquals(listOf(GoalActivity("g", "running", 2.0)), activity.goals)
        val source = obj("title" to "문서", "source" to "자료함", "text" to "근거")
        val answer = ChatTurn.from(obj("text" to "답변", "sources" to JSONArray(listOf(source))), "질문")
        assertEquals(listOf(ChatSource("문서", "자료함", "근거")), answer.sources)
        assertTrue(ChatTurn.from(obj("query" to "질문", "text" to "답변")).sources.isEmpty())
    }
}
