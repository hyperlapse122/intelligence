import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import uniffi.probe_notes.Note
import uniffi.probe_notes.NoteException
import uniffi.probe_notes.Save
import uniffi.probe_notes.readNote
import uniffi.probe_notes.readSave
import uniffi.probe_notes.writeSave

class RoundTripTest {
    @Test
    fun `a note survives the round trip`() {
        val case = JSONObject(File("../tests/round-trip.json").readText())
        val save = case.getJSONObject("save").let {
            Save(it.getString("request"), it.getString("text"), it.getInt("version").toUInt())
        }
        val body = writeSave(save)
        assertEquals(case.getString("body"), body)
        assertEquals(save, readSave(body))
        assertEquals(Note(save.text, 3u, case.getString("summary")), readNote(case.getString("answer")))
        assertThrows(NoteException.Empty::class.java) { writeSave(save.copy(text = case.getString("blank"))) }
    }
}
