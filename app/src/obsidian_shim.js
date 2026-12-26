// MindVault's Obsidian compatibility shim (Wave 12).
//
// Prepended to an Obsidian-shaped plugin bundle (one that does
// require("obsidian")) before evaluation in the QuickJS plugin
// host, with a postlude that instantiates the exported Plugin
// subclass. It implements the subset of the Obsidian API that maps
// honestly onto MindVault's capability-gated `mindvault.*` API:
// commands (plain, editorCallback, checkCallback,
// editorCheckCallback), ribbon icons, notices, markdown code-block
// processors, saved data, vault reads/writes of markdown notes, and
// the active editor (getValue/getSelection/replaceSelection/
// getCursor/setCursor/setSelection/getLine/replaceRange — over the
// note body; frontmatter is not part of the editor value here).
//
// Everything else either throws a named error or logs and no-ops —
// never a silent fake. There is no DOM, no Electron, no Node, and
// no network, because the host has none to give.
// The feasibility record is context/obsidian-compat.md.
//
// The host substitutes __MV_MANIFEST_ID__ / __MV_MANIFEST_NAME__
// (JSON string literals) before evaluation.
"use strict";

const __mvObsidian = (() => {
  function unsupported(what) {
    throw new Error(
      "MindVault Obsidian shim: " + what + " is not supported " +
      "(see context/obsidian-compat.md)"
    );
  }
  function slug(text) {
    const out = String(text == null ? "" : text)
      .toLowerCase()
      .replace(/[^a-z0-9-_]+/g, "-")
      .replace(/^-+|-+$/g, "");
    return out || "item";
  }

  class Notice {
    constructor(message) {
      mindvault.notice(String(message == null ? "" : message));
    }
    setMessage(message) {
      mindvault.notice(String(message == null ? "" : message));
      return this;
    }
    hide() {}
  }

  class TAbstractFile {
    constructor(path) {
      this.path = String(path || "");
      const parts = this.path.split("/");
      this.name = parts[parts.length - 1] || this.path;
      this.parent = null;
      this.vault = __mvApp.vault;
    }
  }
  class TFile extends TAbstractFile {
    constructor(path) {
      super(path);
      const dot = this.name.lastIndexOf(".");
      this.basename = dot > 0 ? this.name.slice(0, dot) : this.name;
      this.extension = dot > 0 ? this.name.slice(dot + 1) : "";
      this.stat = { ctime: 0, mtime: 0, size: 0 };
    }
  }
  class TFolder extends TAbstractFile {
    constructor(path) {
      super(path);
      this.children = [];
    }
    isRoot() {
      return this.path === "" || this.path === "/";
    }
  }

  function normalizePath(path) {
    return String(path || "")
      .replace(/\\/g, "/")
      .replace(/^\.\//, "")
      .replace(/\/{2,}/g, "/");
  }

  // A text-collecting stand-in for the element Obsidian hands to
  // code-block processors. Only text survives: createEl/setText
  // with text content is captured, classes/styles are dropped.
  function textElement(sink) {
    const el = {
      createEl(tag, opts) {
        if (opts && opts.text != null) sink.push(String(opts.text));
        return textElement(sink);
      },
      createDiv(opts) {
        return el.createEl("div", opts);
      },
      createSpan(opts) {
        return el.createEl("span", opts);
      },
      setText(text) {
        sink.length = 0;
        sink.push(String(text == null ? "" : text));
      },
      appendText(text) {
        sink.push(String(text == null ? "" : text));
      },
      empty() {
        sink.length = 0;
      },
      addClass() {},
      removeClass() {},
      toggleClass() {},
      setAttr() {},
      setAttrs() {},
      addEventListener() {},
    };
    return el;
  }

  class Component {
    constructor() {
      this._mvChildren = [];
    }
    onload() {}
    onunload() {}
    load() {
      this.onload();
    }
    unload() {
      for (const child of this._mvChildren) {
        if (child && child.unload) child.unload();
      }
      this.onunload();
    }
    addChild(child) {
      this._mvChildren.push(child);
      if (child && child.load) child.load();
      return child;
    }
    removeChild(child) {
      if (child && child.unload) child.unload();
      return child;
    }
    register() {}
    registerEvent() {}
    registerDomEvent() {}
    registerInterval(id) {
      return id;
    }
  }

  // Setting rows captured into host-rendered settings. Only toggle
  // and text survive; the plugin reads values back via loadData on
  // next load (host setting changes do not call onChange live).
  class Setting {
    constructor(containerEl) {
      this.containerEl = containerEl;
      this._mvName = "";
      this._mvDesc = "";
    }
    setName(name) {
      this._mvName = String(name || "");
      return this;
    }
    setDesc(desc) {
      this._mvDesc = String(desc || "");
      return this;
    }
    setHeading() {
      return this;
    }
    setClass() {
      return this;
    }
    setTooltip() {
      return this;
    }
    setDisabled() {
      return this;
    }
    _register(kind, value) {
      if (!this._mvName) return;
      try {
        mindvault.settings.register({
          key: slug(this._mvName),
          title: this._mvName.slice(0, 120),
          description: this._mvDesc,
          type: kind,
          default: value,
        });
      } catch (error) {
        console.warn("setting not registered: " + error);
      }
    }
    addToggle(callback) {
      const toggle = {
        _value: false,
        setValue(value) {
          this._value = !!value;
          return this;
        },
        getValue() {
          return this._value;
        },
        onChange() {
          return this;
        },
        setDisabled() {
          return this;
        },
        setTooltip() {
          return this;
        },
      };
      callback(toggle);
      this._register("toggle", toggle._value);
      return this;
    }
    addText(callback) {
      return this._addTextLike(callback);
    }
    addTextArea(callback) {
      return this._addTextLike(callback);
    }
    _addTextLike(callback) {
      const field = {
        _value: "",
        setValue(value) {
          this._value = String(value == null ? "" : value);
          return this;
        },
        getValue() {
          return this._value;
        },
        setPlaceholder() {
          return this;
        },
        onChange() {
          return this;
        },
        setDisabled() {
          return this;
        },
      };
      callback(field);
      this._register("text", field._value);
      return this;
    }
    addDropdown() {
      console.warn("MindVault shim: dropdown settings are not rendered");
      return this;
    }
    addSlider() {
      console.warn("MindVault shim: slider settings are not rendered");
      return this;
    }
    addButton() {
      return this;
    }
    addExtraButton() {
      return this;
    }
    addColorPicker() {
      console.warn("MindVault shim: colour-picker settings are not rendered");
      return this;
    }
    then(callback) {
      callback(this);
      return this;
    }
  }

  class PluginSettingTab extends Component {
    constructor(app, plugin) {
      super();
      this.app = app;
      this.plugin = plugin;
      this.containerEl = textElement([]);
    }
    display() {}
    hide() {}
  }

  class Modal extends Component {
    constructor(app) {
      super();
      this.app = app;
      this.contentEl = textElement([]);
      this.titleEl = textElement([]);
    }
    open() {
      unsupported("Modal dialogs");
    }
    close() {}
    onOpen() {}
    onClose() {}
  }
  class SuggestModal extends Modal {}
  class FuzzySuggestModal extends Modal {}

  // The host editor API speaks byte offsets into the note body;
  // JS strings index UTF-16 code units. Convert by walking code
  // points and counting UTF-8 bytes (no TextEncoder in QuickJS).
  function utf8Length(text) {
    let bytes = 0;
    for (const ch of text) {
      const cp = ch.codePointAt(0);
      bytes += cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4;
    }
    return bytes;
  }
  function byteOffsetToIndex(text, byteOffset) {
    let bytes = 0;
    let index = 0;
    for (const ch of text) {
      if (bytes >= byteOffset) break;
      bytes += utf8Length(ch);
      index += ch.length;
    }
    return index;
  }
  // Obsidian EditorPosition {line, ch} -> host byte offset.
  function positionToByteOffset(text, pos) {
    const lines = text.split("\n");
    const line = Math.max(0, Math.min(pos && pos.line | 0, lines.length - 1));
    let index = 0;
    for (let i = 0; i < line; i++) index += lines[i].length + 1;
    index += Math.max(0, Math.min(pos && pos.ch | 0, lines[line].length));
    return utf8Length(text.slice(0, index));
  }

  // An Obsidian Editor over mindvault.editor.*. Every method goes
  // back to the host working copy, so reads after a write in the
  // same command see the write. Returns null when no note is open.
  function makeEditor() {
    if (mindvault.editor.getValue() === null) return null;
    const editor = {
      getValue() {
        return mindvault.editor.getValue() || "";
      },
      getSelection() {
        return mindvault.editor.getSelection() || "";
      },
      somethingSelected() {
        return editor.getSelection().length > 0;
      },
      replaceSelection(text) {
        mindvault.editor.replaceSelection(String(text == null ? "" : text));
      },
      getCursor() {
        const cursor = mindvault.editor.getCursor();
        return cursor ? { line: cursor.line, ch: cursor.ch } : { line: 0, ch: 0 };
      },
      setCursor(pos) {
        mindvault.editor.setCursor(positionToByteOffset(editor.getValue(), pos));
      },
      setSelection(anchor, head) {
        const text = editor.getValue();
        mindvault.editor.setSelection(
          positionToByteOffset(text, anchor),
          positionToByteOffset(text, head || anchor)
        );
      },
      getLine(line) {
        const lines = editor.getValue().split("\n");
        return line >= 0 && line < lines.length ? lines[line] : "";
      },
      lineCount() {
        return editor.getValue().split("\n").length;
      },
      lastLine() {
        return editor.lineCount() - 1;
      },
      getRange(from, to) {
        const text = editor.getValue();
        const start = byteOffsetToIndex(text, positionToByteOffset(text, from));
        const end = byteOffsetToIndex(text, positionToByteOffset(text, to));
        return text.slice(Math.min(start, end), Math.max(start, end));
      },
      replaceRange(text, from, to) {
        const value = editor.getValue();
        const start = positionToByteOffset(value, from);
        const end = to ? positionToByteOffset(value, to) : start;
        mindvault.editor.setSelection(start, end);
        mindvault.editor.replaceSelection(String(text == null ? "" : text));
      },
      getDoc() {
        return editor;
      },
      focus() {},
      blur() {},
      refresh() {},
      scrollIntoView() {},
      transaction() {
        unsupported("editor.transaction");
      },
      processLines() {
        unsupported("editor.processLines");
      },
    };
    return editor;
  }

  class MarkdownView extends Component {
    constructor() {
      super();
      this.editor = makeEditor();
      const active = mindvault.workspace.activeNote();
      this.file = active && active.path ? new TFile(active.path) : null;
    }
    getViewType() {
      return "markdown";
    }
  }

  const __mvApp = {
    vault: {
      getMarkdownFiles() {
        return mindvault.vault.listNotes().map((note) => new TFile(note.path));
      },
      getFiles() {
        return this.getMarkdownFiles();
      },
      getAllLoadedFiles() {
        return this.getMarkdownFiles();
      },
      getAbstractFileByPath(path) {
        const wanted = normalizePath(path);
        const found = mindvault.vault
          .listNotes()
          .some((note) => note.path === wanted);
        return found ? new TFile(wanted) : null;
      },
      getRoot() {
        return new TFolder("");
      },
      read(file) {
        const text = mindvault.vault.readNote(file.path);
        return Promise.resolve(text == null ? "" : text);
      },
      cachedRead(file) {
        return this.read(file);
      },
      create(path, data) {
        mindvault.vault.createNote(normalizePath(path), String(data || ""));
        return Promise.resolve(new TFile(normalizePath(path)));
      },
      createFolder() {
        unsupported("vault.createFolder");
      },
      modify(file, data) {
        mindvault.vault.writeNote(file.path, String(data || ""));
        return Promise.resolve();
      },
      append(file, data) {
        mindvault.vault.appendNote(file.path, String(data || ""));
        return Promise.resolve();
      },
      delete() {
        unsupported("vault.delete");
      },
      trash() {
        unsupported("vault.trash");
      },
      rename() {
        unsupported("vault.rename");
      },
      on() {
        console.warn("MindVault shim: vault events do not fire");
        return {};
      },
      off() {},
      offref() {},
      adapter: {
        exists() {
          unsupported("vault.adapter");
        },
        read() {
          unsupported("vault.adapter");
        },
        write() {
          unsupported("vault.adapter");
        },
      },
      configDir: ".mindvault",
      getName() {
        return "";
      },
    },
    workspace: {
      getActiveFile() {
        const active = mindvault.workspace.activeNote();
        return active && active.path ? new TFile(active.path) : null;
      },
      getActiveViewOfType(type) {
        if (type === MarkdownView && mindvault.editor.getValue() !== null) {
          return new MarkdownView();
        }
        return null;
      },
      get activeEditor() {
        const editor = makeEditor();
        if (!editor) return null;
        const active = mindvault.workspace.activeNote();
        return {
          editor: editor,
          file: active && active.path ? new TFile(active.path) : null,
        };
      },
      getLeaf() {
        unsupported("workspace leaves/views");
      },
      openLinkText() {
        unsupported("workspace.openLinkText");
      },
      on() {
        console.warn("MindVault shim: workspace events do not fire");
        return {};
      },
      off() {},
      offref() {},
      onLayoutReady(callback) {
        callback();
      },
      trigger() {},
    },
    metadataCache: {
      getFileCache() {
        return null;
      },
      getCache() {
        return null;
      },
      getFirstLinkpathDest() {
        return null;
      },
      on() {
        return {};
      },
      off() {},
      offref() {},
    },
    fileManager: {
      generateMarkdownLink() {
        unsupported("fileManager.generateMarkdownLink");
      },
    },
    keymap: {},
    scope: {},
    setting: {
      open() {
        unsupported("app.setting.open");
      },
    },
    internalPlugins: { getPluginById() { return null; } },
    plugins: { getPlugin() { return null; }, enabledPlugins: new Set() },
    commands: {
      executeCommandById() {
        unsupported("app.commands.executeCommandById");
      },
      listCommands() {
        return [];
      },
    },
  };

  class Plugin extends Component {
    constructor(app, manifest) {
      super();
      this.app = app || __mvApp;
      this.manifest = manifest || {};
      this._mvRibbonCount = 0;
      // Saved data rides the host settings store under one key,
      // registered up front so loadData/saveData work before any
      // setting tab exists. It shows in Settings → Plugins as a
      // text row: visible, editable, honest.
      try {
        mindvault.settings.register({
          key: "obsidian-data",
          title: "Saved data (Obsidian shim)",
          description:
            "This plugin's loadData/saveData JSON, stored by the compatibility shim.",
          type: "text",
          default: "",
        });
      } catch (error) {
        console.warn("saved-data setting not registered: " + error);
      }
    }
    addCommand(command) {
      if (!command || !command.id) {
        console.warn("MindVault shim: addCommand without an id is skipped");
        return command;
      }
      // Plain, editor, and check callbacks all register. Check
      // callbacks cannot gate palette visibility here (the host
      // palette lists every registered command), so they are
      // invoked with checking=false when the command runs, which
      // is the half that does the work; an editor command run
      // with no note open says so instead of failing obscurely.
      let run = null;
      if (typeof command.editorCallback === "function") {
        run = () => {
          const editor = makeEditor();
          if (!editor) {
            new Notice("Open a note first");
            return;
          }
          const active = mindvault.workspace.activeNote();
          command.editorCallback(editor, {
            file: active && active.path ? new TFile(active.path) : null,
          });
        };
      } else if (typeof command.editorCheckCallback === "function") {
        run = () => {
          const editor = makeEditor();
          if (!editor) {
            new Notice("Open a note first");
            return;
          }
          const active = mindvault.workspace.activeNote();
          command.editorCheckCallback(false, editor, {
            file: active && active.path ? new TFile(active.path) : null,
          });
        };
      } else if (typeof command.checkCallback === "function") {
        run = () => command.checkCallback(false);
      } else if (typeof command.callback === "function") {
        run = () => command.callback();
      }
      if (!run) {
        console.warn(
          "MindVault shim: command " + command.id +
            " has no callback/editorCallback/checkCallback; skipped"
        );
        return command;
      }
      mindvault.commands.register({
        id: slug(command.id),
        title: String(command.name || command.id),
        callback: run,
      });
      return command;
    }
    removeCommand() {}
    addRibbonIcon(icon, title, callback) {
      this._mvRibbonCount += 1;
      const id = "ribbon-" + slug(title) + "-" + this._mvRibbonCount;
      mindvault.commands.register({
        id: id,
        title: String(title || "Ribbon action"),
        callback: () => callback(),
      });
      mindvault.ribbon.add({
        id: id,
        icon: String(icon || "sparkles"),
        title: String(title || "Ribbon action"),
        command: id,
      });
      return textElement([]);
    }
    addSettingTab(tab) {
      // Render the tab once against the capture stubs so its
      // toggle/text rows become host settings.
      try {
        if (tab && typeof tab.display === "function") tab.display();
      } catch (error) {
        console.warn("settings tab display failed: " + error);
      }
    }
    addStatusBarItem() {
      unsupported("addStatusBarItem");
    }
    registerMarkdownPostProcessor(processor) {
      // Obsidian post-processors mutate a DOM element; MindVault's
      // are text-in/text-out. A processor that returns a string
      // works; one that only mutates the element leaves the
      // markdown unchanged (and says so once in the log).
      let warned = false;
      mindvault.markdown.registerPostProcessor((markdown, path) => {
        const sink = [];
        const context = {
          sourcePath: path || "",
          frontmatter: null,
          addChild() {},
          getSectionInfo() {
            return null;
          },
        };
        const result = processor(textElement(sink), context);
        if (typeof result === "string") return result;
        if (!warned) {
          warned = true;
          console.warn(
            "MindVault shim: DOM-mutating markdown post-processors cannot " +
              "change the rendered note; markdown left unchanged"
          );
        }
        return null;
      });
    }
    registerMarkdownCodeBlockProcessor(language, handler) {
      mindvault.markdown.registerFence(String(language).toLowerCase(), (code) => {
        const sink = [];
        const context = {
          sourcePath: "",
          frontmatter: null,
          addChild() {},
          getSectionInfo() {
            return null;
          },
        };
        handler(code, textElement(sink), context);
        return sink.join("\n");
      });
    }
    registerView() {
      unsupported("registerView (custom views)");
    }
    registerEditorExtension() {
      unsupported("registerEditorExtension (CodeMirror extensions)");
    }
    registerExtensions() {
      unsupported("registerExtensions");
    }
    registerObsidianProtocolHandler() {
      unsupported("registerObsidianProtocolHandler");
    }
    registerHoverLinkSource() {
      unsupported("registerHoverLinkSource");
    }
    loadData() {
      try {
        const raw = mindvault.settings.get("obsidian-data");
        return Promise.resolve(raw ? JSON.parse(raw) : null);
      } catch (error) {
        console.warn("loadData failed: " + error);
        return Promise.resolve(null);
      }
    }
    saveData(data) {
      try {
        mindvault.settings.set(
          "obsidian-data",
          data == null ? "" : JSON.stringify(data)
        );
      } catch (error) {
        console.warn("saveData failed: " + error);
      }
      return Promise.resolve();
    }
  }

  return {
    Plugin,
    PluginSettingTab,
    Setting,
    Notice,
    TFile,
    TFolder,
    TAbstractFile,
    Component,
    MarkdownView,
    Modal,
    SuggestModal,
    FuzzySuggestModal,
    normalizePath,
    setIcon() {},
    addIcon() {},
    getIcon() {
      return null;
    },
    Platform: {
      isDesktop: true,
      isMobile: false,
      isDesktopApp: true,
      isMobileApp: false,
      isMacOS: false,
      isWin: false,
      isLinux: true,
      isIosApp: false,
      isAndroidApp: false,
    },
    apiVersion: "mindvault-shim-1",
    requestUrl() {
      unsupported("requestUrl (network)");
    },
    request() {
      unsupported("request (network)");
    },
    __mvApp,
  };
})();

function require(name) {
  if (name === "obsidian") return __mvObsidian;
  throw new Error(
    "MindVault Obsidian shim: require('" + name + "') is not available " +
      "(no Node, no Electron, no network in the plugin sandbox)"
  );
}
