// Word Count — the example MindVault plugin (host v1).
//
// Everything this plugin can do goes through the `mindvault` global the
// host injects, and only within the permissions declared in
// manifest.json and granted in Settings -> Plugins. There is no
// filesystem, network, require() or fetch in here: the sandbox is the
// point. See context/plugin-api.md in the MindVault repo.

function countWords(text) {
  const trimmed = text.trim();
  if (trimmed === "") return 0;
  return trimmed.split(/\s+/).length;
}

function countActiveNote() {
  const note = mindvault.workspace.activeNote();
  if (!note) {
    mindvault.notice("Word Count: open a note first");
    return;
  }
  const prefix = mindvault.settings.get("prefix") || "Words";
  const words = countWords(note.content);
  const message = prefix + " in \u201c" + note.title + "\u201d: " + words;
  mindvault.notice(mindvault.settings.get("shout") ? message.toUpperCase() : message);
}

function onload() {
  mindvault.settings.register({
    key: "prefix",
    title: "Notice prefix",
    description: "Word the count notice starts with.",
    type: "text",
    default: "Words",
  });
  mindvault.settings.register({
    key: "shout",
    title: "Shout the result",
    description: "Show the count notice in upper case.",
    type: "toggle",
    default: false,
  });

  mindvault.commands.register({
    id: "count-words",
    title: "Count words in active note",
    callback: countActiveNote,
  });
  mindvault.commands.register({
    id: "count-vault-words",
    title: "Count words in whole vault",
    callback: function () {
      let total = 0;
      let notes = 0;
      for (const note of mindvault.vault.listNotes()) {
        const content = mindvault.vault.readNote(note.path);
        if (content !== null) {
          total += countWords(content);
          notes += 1;
        }
      }
      mindvault.notice("Words in vault: " + total + " across " + notes + " notes");
    },
  });

  // Editor API (editor-write): insert the count at the cursor.
  // The edit lands in the live buffer as one undo step; if text
  // is selected, insertAtCursor keeps it (replaceSelection would
  // splice over it instead).
  mindvault.commands.register({
    id: "insert-word-count",
    title: "Insert word count at cursor",
    callback: function () {
      const note = mindvault.workspace.activeNote();
      if (!note) {
        mindvault.notice("Word Count: open a note first");
        return;
      }
      const words = countWords(note.content);
      mindvault.editor.insertAtCursor("(" + words + " words)");
    },
  });

  mindvault.ribbon.add({
    id: "count",
    icon: "zap",
    title: "Count words in active note",
    command: "count-words",
  });

  // A ```wordcount fence renders as a card with the fence body's
  // word count. The fence body is data handed to this function;
  // MindVault never evaluates JavaScript from a note.
  mindvault.markdown.registerFence("wordcount", function (code) {
    return countWords(code) + " words";
  });

  // Post-processors transform markdown for host-driven renders
  // (e.g. PDF export). The stored note is never touched.
  mindvault.markdown.registerPostProcessor(function (markdown) {
    return markdown + "\n\n---\n\n*" + countWords(markdown) + " words (Word Count plugin)*\n";
  });

  console.log("Word Count loaded");
}

function onunload() {
  console.log("Word Count unloaded");
}
