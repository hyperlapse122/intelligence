package io.intelligence.orbit

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.util.Base64

internal data class ChatSource(val title: String, val source: String, val text: String)
internal data class ChatTurn(val query: String, val text: String, val sources: List<ChatSource>) {
    companion object {
        fun from(reply: Obj, query: String = reply.getString("query")) = ChatTurn(
            query, reply.getString("text"), reply.list("sources").objects().map {
                ChatSource(it.getString("title"), it.getString("source"), it.getString("text"))
            },
        )
    }
}

internal data class GraphEdge(val subject: String, val predicate: String, val target: String)
internal data class GraphPage(
    val names: List<String>,
    val edges: List<GraphEdge>,
    val node: String?,
    val links: Int,
    val offset: Int,
    val generation: String,
) {
    val nextOffset: Int? get() = (offset + edges.size).takeIf { edges.isNotEmpty() && it < links }

    fun requestNext(filter: String): Obj? = nextOffset?.let {
        obj("filter" to filter, "node" to node, "offset" to it, "generation" to generation)
    }

    companion object {
        fun from(reply: Obj, offset: Int) = GraphPage(
            reply.getJSONArray("names").strings(),
            reply.getJSONArray("edges").objects().map {
                GraphEdge(it.getString("subject"), it.getString("predicate"), it.getString("object"))
            },
            if (reply.isNull("node")) null else reply.getString("node"),
            reply.getInt("links"),
            offset,
            reply.getString("generation"),
        )
    }
}

internal data class GoalActivity(val id: String, val state: String, val spent: Double)
internal data class WorkspaceActivity(val goals: List<GoalActivity>, val approvals: Int?, val notify: Boolean, val pendingIncomplete: Boolean) {
    companion object {
        fun from(reply: Obj): WorkspaceActivity {
            val goals = reply.getJSONObject("goals")
            return WorkspaceActivity(
                goals.keys().asSequence().sorted().map {
                    val pair = goals.getJSONArray(it)
                    GoalActivity(it, pair.getString(0), pair.getDouble(1))
                }.toList(),
                if (reply.isNull("approvals")) null else reply.getInt("approvals"),
                reply.getBoolean("notify"),
                reply.optBoolean("pending_incomplete"),
            )
        }
    }
}

internal data class DirectoryUser(val name: String, val admin: Boolean, val active: Boolean)
internal data class DirectoryTeam(val name: String, val members: Set<String>)
internal data class Directory(
    val organization: String, val revision: String, val users: List<DirectoryUser>, val teams: List<DirectoryTeam>,
) {
    companion object {
        fun from(reply: Obj): Directory {
            val users = reply.getJSONObject("users")
            val teams = reply.getJSONObject("teams")
            return Directory(
                reply.getString("organization"), reply.getString("revision"),
                users.keys().asSequence().sorted().map {
                    val user = users.getJSONObject(it)
                    DirectoryUser(it, user.getBoolean("admin"), user.getBoolean("active"))
                }.toList(),
                teams.keys().asSequence().sorted().map {
                    DirectoryTeam(it, teams.getJSONObject(it).getJSONArray("members").strings().toSet())
                }.toList(),
            )
        }
    }
}

internal const val CAPTURE_LIMIT = 640 * 1024
internal const val CAPTURE_DESCRIPTION_LIMIT = 2048

internal fun String.exceedsDescriptionLimit() = codePointCount(0, length) > CAPTURE_DESCRIPTION_LIMIT

internal class InvalidCapture(val tooLarge: Boolean = false) : IllegalArgumentException()

internal class CaptureFile private constructor(val name: String, val mime: String, private val bytes: ByteArray) {
    val requiresDescription: Boolean =
        !mime.startsWith("text/") || bytes.toString(Charsets.UTF_8).take(CAPTURE_DESCRIPTION_LIMIT).isBlank()

    fun arguments(requestId: String, description: String): Obj {
        val note = description.trim()
        require(!note.exceedsDescriptionLimit() && (!requiresDescription || note.isNotEmpty()))
        return obj("request_id" to requestId, "description" to note, "name" to name, "mime" to mime,
            "data" to Base64.getEncoder().encodeToString(bytes))
    }

    companion object {
        fun read(name: String, mime: String, input: InputStream): CaptureFile {
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(8192)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                if (output.size() + count > CAPTURE_LIMIT) throw InvalidCapture(tooLarge = true)
                output.write(buffer, 0, count)
            }
            if (output.size() == 0) throw InvalidCapture()
            return CaptureFile(name, mime, output.toByteArray())
        }

        fun sharedText(text: String): CaptureFile {
            if (text.length > CAPTURE_LIMIT) throw InvalidCapture(tooLarge = true)
            return text.byteInputStream().use { read("shared-text.txt", "text/plain", it) }
        }

        fun open(resolver: ContentResolver, uri: Uri): CaptureFile {
            require(uri.scheme == ContentResolver.SCHEME_CONTENT)
            val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
                ?.substringAfterLast('/')?.substringAfterLast('\\')?.take(255)?.takeIf { it.isNotBlank() }
                ?: "attachment"
            val mime = resolver.getType(uri)?.substringBefore(';')?.take(128) ?: "application/octet-stream"
            return resolver.openInputStream(uri)?.use { read(name, mime, it) } ?: throw InvalidCapture()
        }
    }
}
