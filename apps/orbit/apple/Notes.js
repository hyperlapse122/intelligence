// Run with osascript -l JavaScript in the Notes user's login session.
function run(argv) {
    const app = Application("com.apple.Notes");
    const selection = JSON.parse(argv[0]).sort();

    function inventory() {
        const accounts = [];
        const entries = [];
        for (const account of app.accounts()) {
            const accountID = account.id();
            if (typeof accountID !== "string" || !accountID) {
                throw new Error("Missing Notes account ID");
            }
            if (selection.length && !selection.includes(accountID)) continue;
            accounts.push(accountID);
            for (const note of account.notes()) {
                const id = note.id();
                const protectedNote = note.passwordProtected();
                if (typeof id !== "string" || !id || typeof protectedNote !== "boolean") {
                    throw new Error("Missing Notes metadata");
                }
                const version = protectedNote ? null : note.modificationDate().toISOString();
                entries.push({note, id, protectedNote, version, accountID});
            }
        }
        accounts.sort();
        if (!accounts.length || (selection.length &&
            JSON.stringify(accounts) !== JSON.stringify(selection))) {
            throw new Error("Missing Notes account");
        }
        entries.sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
        return {accounts, entries};
    }

    const before = inventory();
    const items = [];
    let size = 0;
    for (const entry of before.entries) {
        if (entry.protectedNote) continue;
        const note = entry.note;
        if (note.id() !== entry.id || note.passwordProtected() !== false) {
            throw new Error("Note changed during read");
        }
        const item = {id: entry.id, title: note.name(), text: note.plaintext()};
        size += item.title.length + item.text.length;
        // Cheap lower bounds before serialization. The reader checks UTF-8 sizes.
        if (items.length >= 100000 || item.text.length > 4194304 || size > 268435456) {
            throw new Error("Oversized Notes collection");
        }
        items.push(item);
    }
    const after = inventory();
    if (JSON.stringify(before.accounts) !== JSON.stringify(after.accounts) ||
        before.entries.length !== after.entries.length || before.entries.some((entry, i) =>
            entry.id !== after.entries[i].id || entry.version !== after.entries[i].version ||
            entry.accountID !== after.entries[i].accountID ||
            entry.protectedNote !== after.entries[i].protectedNote
        )) {
        throw new Error("Notes collection changed during read");
    }
    return JSON.stringify({complete: true, items});
}
