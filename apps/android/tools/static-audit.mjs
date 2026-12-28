// Static audit for apps/android (no JDK/Android SDK required).
// Usage: node apps/android/tools/static-audit.mjs
// Checks: XML well-formedness, resource references, manifest class names, token hex parity,
// Kotlin delimiter balance, package/path match, imports, duplicate declarations,
// UniSyncBridge call signatures, and unimported symbol usage. Exit code 1 on any error.
import { readFileSync, readdirSync, statSync, existsSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const androidRoot = resolve(here, "..");
const repoRoot = resolve(androidRoot, "../..");
const mainDir = join(androidRoot, "app/src/main");
const ktRoot = join(mainDir, "java");
const resDir = join(mainDir, "res");

const errors = [];
const warnings = [];
const err = (file, msg) => errors.push(`${relative(androidRoot, file)}: ${msg}`);
const warn = (file, msg) => warnings.push(`${relative(androidRoot, file)}: ${msg}`);

function walk(dir, ext, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const st = statSync(p);
    if (st.isDirectory()) walk(p, ext, out);
    else if (p.endsWith(ext)) out.push(p);
  }
  return out;
}

// ───────────────────────── XML well-formedness ─────────────────────────
function checkXml(file) {
  const src = readFileSync(file, "utf8");
  if (src.charCodeAt(0) === 0xfeff) err(file, "BOM at start of XML");
  const stack = [];
  const re = /<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!\[CDATA\[[\s\S]*?\]\]>|<(\/?)([A-Za-z_][\w:.-]*)((?:\s+[\w:.-]+\s*=\s*(?:"[^"<]*"|'[^'<]*'))*)\s*(\/?)>/g;
  let last = 0;
  let m;
  let rootClosed = false;
  let roots = 0;
  while ((m = re.exec(src))) {
    const between = src.slice(last, m.index);
    if (/</.test(between)) { err(file, `stray '<' near offset ${last}`); return; }
    last = re.lastIndex;
    if (!m[2]) continue; // comment / pi / cdata
    const [, closing, tag, , selfClose] = m;
    if (closing) {
      const open = stack.pop();
      if (open !== tag) { err(file, `closing </${tag}> does not match <${open}>`); return; }
      if (!stack.length) rootClosed = true;
    } else {
      if (rootClosed) { err(file, "content after root element"); return; }
      if (!stack.length) roots++;
      if (!selfClose) stack.push(tag);
      else if (!stack.length) rootClosed = true;
    }
  }
  if (/</.test(src.slice(last))) err(file, "unparsed '<' at end of file");
  if (stack.length) err(file, `unclosed <${stack[stack.length - 1]}>`);
  if (roots !== 1) err(file, `expected exactly 1 root element, found ${roots}`);
}

const xmlFiles = [...walk(resDir, ".xml"), join(mainDir, "AndroidManifest.xml")];
xmlFiles.forEach(checkXml);

// ───────────────────────── Kotlin lexing ─────────────────────────
// Strips comments/strings (keeping length of lines) and verifies delimiter balance,
// including string templates `${ ... }` and nested block comments.
function lexKotlin(file, src) {
  let out = "";
  const stack = []; // expected closers; entries: ")", "]", "}", or "T" (template close brace)
  let i = 0;
  const n = src.length;
  const pairs = { "(": ")", "[": "]", "{": "}" };
  const lineOf = (idx) => src.slice(0, idx).split("\n").length;
  const fail = (idx, msg) => { err(file, `line ${lineOf(idx)}: ${msg}`); return null; };

  function readString(raw) {
    // i points after the opening quote(s); returns false if unterminated
    while (i < n) {
      const ch = src[i];
      if (raw) {
        if (src.startsWith('"""', i)) { i += 3; while (src[i] === '"') i++; return true; }
      } else {
        if (ch === "\\") { i += 2; continue; }
        if (ch === '"') { i++; return true; }
        if (ch === "\n") return false;
      }
      if (ch === "$" && src[i + 1] === "{") {
        i += 2;
        stack.push("T");
        return "template";
      }
      if (ch === "\n") out += "\n";
      i++;
    }
    return false;
  }

  let inString = []; // stack of {raw} for strings suspended by a template
  while (i < n) {
    const ch = src[i];
    const two = src.slice(i, i + 2);
    if (two === "//") { while (i < n && src[i] !== "\n") i++; continue; }
    if (two === "/*") {
      let depth = 1; i += 2;
      while (i < n && depth) {
        if (src.startsWith("/*", i)) { depth++; i += 2; }
        else if (src.startsWith("*/", i)) { depth--; i += 2; }
        else { if (src[i] === "\n") out += "\n"; i++; }
      }
      if (depth) return fail(i, "unterminated block comment");
      continue;
    }
    if (src.startsWith('"""', i)) {
      i += 3; out += '""';
      const r = readString(true);
      if (r === "template") { inString.push(true); continue; }
      if (!r) return fail(i, "unterminated raw string");
      continue;
    }
    if (ch === '"') {
      i++; out += '""';
      const r = readString(false);
      if (r === "template") { inString.push(false); continue; }
      if (!r) return fail(i, "unterminated string");
      continue;
    }
    if (ch === "'") {
      // char literal
      const m = /^'(?:\\u[0-9a-fA-F]{4}|\\.|[^'\\])'/.exec(src.slice(i, i + 8));
      if (m) { i += m[0].length; out += "' '"; continue; }
    }
    if (pairs[ch]) { stack.push(pairs[ch]); out += ch; i++; continue; }
    if (ch === ")" || ch === "]" || ch === "}") {
      const top = stack.pop();
      if (ch === "}" && top === "T") {
        i++;
        const raw = inString.pop();
        const r = readString(raw);
        if (r === "template") { inString.push(raw); continue; }
        if (!r) return fail(i, "unterminated string after template");
        continue;
      }
      if (top !== ch) return fail(i, `unexpected '${ch}' (expected '${top ?? "nothing"}')`);
      out += ch; i++; continue;
    }
    out += ch; i++;
  }
  if (stack.length) { err(file, `unclosed delimiter(s): ${stack.join(" ")}`); return null; }
  return out;
}

// ───────────────────────── Kotlin collection ─────────────────────────
const ktFiles = walk(ktRoot, ".kt");
const files = new Map(); // path -> info
const declByPkg = new Map(); // pkg -> Map(name -> {file, kind})

function addDecl(pkg, name, kind, file, sig = "") {
  if (!declByPkg.has(pkg)) declByPkg.set(pkg, new Map());
  const m = declByPkg.get(pkg);
  const key = kind === "fun" ? `fun ${name}(${sig})` : name;
  if (m.has(key) && m.get(key).file !== file) {
    err(file, `duplicate top-level declaration '${name}' (also in ${relative(androidRoot, m.get(key).file)})`);
  } else if (m.has(key)) {
    err(file, `duplicate top-level declaration '${name}' in same file`);
  }
  m.set(key, { file, kind, name });
}

// Generated Binder interfaces are JVM declarations too, even before Gradle runs.
for (const file of walk(join(mainDir, "aidl"), ".aidl")) {
  const aidl = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, "");
  const pkg = /^\s*package\s+([\w.]+)\s*;/m.exec(aidl)?.[1];
  const name = /^\s*(?:oneway\s+)?interface\s+(\w+)\s*\{/m.exec(aidl)?.[1];
  if (pkg && name) addDecl(pkg, name, "interface", file);
}

for (const file of ktFiles) {
  const raw = readFileSync(file, "utf8");
  const code = lexKotlin(file, raw);
  if (code == null) continue;
  const pkgMatch = /^\s*package\s+([\w.]+)/m.exec(code);
  const lines = raw.split("\n").length;
  const info = { file, raw, code, lines, pkg: pkgMatch?.[1], imports: [], wildcards: [] };
  files.set(file, info);

  if (!pkgMatch) err(file, "missing package declaration");
  else {
    const expected = relative(ktRoot, dirname(file)).split(sep).join(".");
    if (expected !== info.pkg) err(file, `package '${info.pkg}' does not match directory '${expected}'`);
  }

  const seen = new Set();
  for (const m of code.matchAll(/^\s*import\s+([\w.]+(?:\.\*)?)(?:\s+as\s+(\w+))?\s*$/gm)) {
    const [, fq, alias] = m;
    if (seen.has(fq)) err(file, `duplicate import ${fq}`);
    seen.add(fq);
    if (fq.endsWith(".*")) info.wildcards.push(fq.slice(0, -2));
    else info.imports.push({ fq, simple: alias ?? fq.split(".").pop() });
  }

  // top-level declarations (column 0)
  const topRe = /^(?:@\w+(?:\([^)]*\))?\s*)*(?:(?:public|private|internal|data|enum|sealed|abstract|open|inline|const|suspend|operator|tailrec|annotation|value)\s+)*(?:fun\s+(?=interface\b))?(class|object|interface|fun|val|var|typealias)\s+(?:<[^>]*>\s*)?(?:[\w<>?, ]+\.)?(\w+)/gm;
  for (const m of code.matchAll(topRe)) {
    const line = m[0];
    if (/^\s/.test(line)) continue;
    const [, kind, name] = m;
    if (/\bprivate\b/.test(line.split(kind)[0])) { info.privateTop = (info.privateTop ?? new Set()).add(name); continue; }
    let sig = "";
    if (kind === "fun") {
      const after = code.slice(m.index + m[0].length, m.index + m[0].length + 400);
      const p = /^\s*\(([^)]*)\)/.exec(after);
      sig = (p?.[1] ?? "").replace(/\s+/g, " ").replace(/=[^,]*/g, "");
      const recv = /fun\s+(?:<[^>]*>\s*)?([\w<>?, ]+)\.\w+$/.exec(line);
      if (recv) sig = `${recv[1]}.${sig}`;
    }
    if (info.pkg) addDecl(info.pkg, name, kind, file, sig);
  }
}

// ───────────────────────── Symbol checks ─────────────────────────
const KOTLIN_DEFAULT_TYPES = new Set([
  "Any", "Array", "Boolean", "Byte", "Char", "CharSequence", "Comparable", "Double", "Enum", "Float", "Int", "Long",
  "Nothing", "Number", "Pair", "Triple", "Short", "String", "Throwable", "Unit", "List", "Map", "Set", "MutableList",
  "MutableMap", "MutableSet", "Collection", "Iterable", "Regex", "RegexOption", "Result", "Exception",
  "RuntimeException", "UnsupportedOperationException", "Math", "System", "Thread", "Runnable", "Suppress", "Deprecated", "OptIn", "Volatile",
  "Synchronized", "JvmStatic", "JvmField", "ByteArray", "IntArray", "Function", "Lazy", "StringBuilder", "Locale",
  "UnsatisfiedLinkError", "NoSuchElementException", "IllegalStateException", "IllegalArgumentException", "SecurityException", "Void",
  "ArrayList", "HashMap", "HashSet", "LinkedHashMap", "LinkedHashSet", "Comparator", "MutableCollection", "Sequence", "CharRange", "IntRange", "Annotation", "SuppressWarnings", "Override",
  "Error", "StackOverflowError", "Object", "Class", "Iterator", "ClosedRange", "START_STICKY", "START_NOT_STICKY",
  "JvmOverloads", "JvmName", "BuildConfig", "SuppressLint"
]);

// Compose / Android symbols that are easy to forget to import: symbol -> import FQN (any listed one satisfies).
const KNOWN = {
  padding: ["androidx.compose.foundation.layout.padding"],
  fillMaxWidth: ["androidx.compose.foundation.layout.fillMaxWidth"],
  fillMaxSize: ["androidx.compose.foundation.layout.fillMaxSize"],
  height: ["androidx.compose.foundation.layout.height"],
  width: ["androidx.compose.foundation.layout.width"],
  size: ["androidx.compose.foundation.layout.size"],
  heightIn: ["androidx.compose.foundation.layout.heightIn"],
  aspectRatio: ["androidx.compose.foundation.layout.aspectRatio"],
  navigationBarsPadding: ["androidx.compose.foundation.layout.navigationBarsPadding"],
  statusBarsPadding: ["androidx.compose.foundation.layout.statusBarsPadding"],
  background: ["androidx.compose.foundation.background"],
  border: ["androidx.compose.foundation.border"],
  clickable: ["androidx.compose.foundation.clickable"],
  combinedClickable: ["androidx.compose.foundation.combinedClickable"],
  verticalScroll: ["androidx.compose.foundation.verticalScroll"],
  rememberScrollState: ["androidx.compose.foundation.rememberScrollState"],
  clip: ["androidx.compose.ui.draw.clip"],
  alpha: ["androidx.compose.ui.draw.alpha"],
  rotate: ["androidx.compose.ui.draw.rotate"],
  focusRequester: ["androidx.compose.ui.focus.focusRequester"],
  onFocusChanged: ["androidx.compose.ui.focus.onFocusChanged"],
  semantics: ["androidx.compose.ui.semantics.semantics"],
  contentDescription: ["androidx.compose.ui.semantics.contentDescription"],
  minimumInteractiveComponentSize: ["androidx.compose.material3.minimumInteractiveComponentSize"],
  remember: ["androidx.compose.runtime.remember"],
  mutableStateOf: ["androidx.compose.runtime.mutableStateOf"],
  mutableIntStateOf: ["androidx.compose.runtime.mutableIntStateOf"],
  mutableLongStateOf: ["androidx.compose.runtime.mutableLongStateOf"],
  derivedStateOf: ["androidx.compose.runtime.derivedStateOf"],
  rememberCoroutineScope: ["androidx.compose.runtime.rememberCoroutineScope"],
  rememberSaveable: ["androidx.compose.runtime.saveable.rememberSaveable"],
  collectAsState: ["androidx.compose.runtime.collectAsState"],
  rememberLazyListState: ["androidx.compose.foundation.lazy.rememberLazyListState"],
  rememberModalBottomSheetState: ["androidx.compose.material3.rememberModalBottomSheetState"],
  rememberLauncherForActivityResult: ["androidx.activity.compose.rememberLauncherForActivityResult"],
  rememberInfiniteTransition: ["androidx.compose.animation.core.rememberInfiniteTransition"],
  infiniteRepeatable: ["androidx.compose.animation.core.infiniteRepeatable"],
  animateFloat: ["androidx.compose.animation.core.animateFloat"],
  tween: ["androidx.compose.animation.core.tween"],
  withTransform: ["androidx.compose.ui.graphics.drawscope.withTransform"],
  clipPath: ["androidx.compose.ui.graphics.drawscope.clipPath"],
  luminance: ["androidx.compose.ui.graphics.luminance"],
  toArgb: ["androidx.compose.ui.graphics.toArgb"],
  setContent: ["androidx.activity.compose.setContent"],
  enableEdgeToEdge: ["androidx.activity.enableEdgeToEdge"],
  items: ["androidx.compose.foundation.lazy.items"],
  withContext: ["kotlinx.coroutines.withContext"],
  delay: ["kotlinx.coroutines.delay"],
  launch: ["kotlinx.coroutines.launch"],
  update: ["kotlinx.coroutines.flow.update"],
  getValue: ["androidx.compose.runtime.getValue"],
  setValue: ["androidx.compose.runtime.setValue"],
  dp: ["androidx.compose.ui.unit.dp"],
  sp: ["androidx.compose.ui.unit.sp"],
  em: ["androidx.compose.ui.unit.em"]
};
// Property-style units (`16.dp`, `by` delegates) — only flag when the *usage form* matches.
const USAGE_RE = {
  remember: /(?:^|[^\w.])remember\s*[({]/,
  dp: /\b\d[\d_.]*\.dp\b|\)\.dp\b/, sp: /\b\d[\d_.]*\.sp\b|\)\.sp\b/, em: /\b\d[\d_.]*\.em\b|\)\.em\b/,
  getValue: /\bby\s+(?:remember|mutableStateOf|mutableIntStateOf|mutableLongStateOf|[\w.]+\.collectAsState|rememberSaveable|derivedStateOf|animate|t\.animate)/,
  setValue: /\bvar\s+\w+\s+by\s+(?:remember|mutableStateOf|mutableIntStateOf|mutableLongStateOf|rememberSaveable)/,
  contentDescription: /(?:semantics|clearAndSetSemantics)(?:\([^)]*\))?\s*\{[^}]*\bcontentDescription\s*=/m,
  size: /(?<!\.channel)\.size\s*\(/,
  launch: /\bscope\.launch|\bCoroutineScope\([^)]*\)\.launch/,
  update: /\b_pending\.update\b/
};

const repoSymbols = new Map(); // simple name -> [{pkg, kind, file}]
for (const [pkg, m] of declByPkg) {
  for (const { name, kind, file } of m.values()) {
    if (!repoSymbols.has(name)) repoSymbols.set(name, []);
    repoSymbols.get(name).push({ pkg, kind, file });
  }
}

for (const info of files.values()) {
  const { file, code, imports, wildcards, pkg } = info;
  const importedSimple = new Map(imports.map((i) => [i.simple, i.fq]));
  const samePkg = declByPkg.get(pkg) ?? new Map();
  const samePkgNames = new Set([...samePkg.values()].map((d) => d.name));
  const hasImport = (fq) => imports.some((i) => i.fq === fq) || wildcards.includes(fq.slice(0, fq.lastIndexOf(".")));

  // 1) every import of an in-repo symbol must exist
  for (const { fq } of imports) {
    if (
      fq.startsWith("org.unisync.android.") &&
      !fq.startsWith("org.unisync.android.R") &&
      fq !== "org.unisync.android.BuildConfig"
    ) {
      const pk = fq.slice(0, fq.lastIndexOf("."));
      const name = fq.slice(fq.lastIndexOf(".") + 1);
      const found = [...(declByPkg.get(pk)?.values() ?? [])].some((d) => d.name === name);
      if (!found) err(file, `import ${fq} does not resolve to a top-level declaration`);
    }
  }

  // 2) known Compose / coroutine symbols used without import
  for (const [sym, fqs] of Object.entries(KNOWN)) {
    let used;
    if (USAGE_RE[sym]) used = USAGE_RE[sym].test(code);
    else used = new RegExp(`(?:^|[^\\w.])${sym}\\s*[({]|(?<!canvas)\\.${sym}\\s*[({]`).test(code);
    if (!used) continue;
    if (sym === "contentDescription" && !/semantics/.test(code)) continue;
    if (sym === "launch" && !/\.launch\b/.test(code)) continue;
    // a local/own declaration of the same name satisfies the usage
    if (samePkgNames.has(sym) || new RegExp(`\\bfun\\s+(?:\\w+\\.)?${sym}\\b|\\b(?:val|var)\\s+${sym}\\b`).test(code)) continue;
    if (!fqs.some(hasImport)) warn(file, `uses '${sym}' but lacks import ${fqs[0]}`);
  }

  // 3) PascalCase identifiers (types / composables / enum entries) must resolve
  const declaredHere = new Set();
  for (const m of code.matchAll(/\b(?:class|object|interface|typealias)\s+([A-Z]\w*)/g)) declaredHere.add(m[1]);
  for (const m of code.matchAll(/\b(?:val|var|const val)\s+([A-Z]\w*)/g)) declaredHere.add(m[1]);
  for (const m of code.matchAll(/\bfun\s+(?:<[^>]*>\s*)?(?:[\w<>?.]+\.)?([A-Z]\w*)\s*\(/g)) declaredHere.add(m[1]);
  for (const m of code.matchAll(/<\s*([A-Z]\w*)(?:\s*:[^>]*)?\s*>/g)) if (m[1].length <= 2) declaredHere.add(m[1]); // type params
  for (const m of code.matchAll(/enum class\s+\w+[^{]*\{/g)) {
    let depth = 1, k = m.index + m[0].length, entry = "", first = true;
    for (; k < code.length && depth > 0 && first; k++) {
      const ch = code[k];
      if ("([{".includes(ch)) depth++;
      else if (")]}".includes(ch)) depth--;
      if (depth === 1 && (ch === "," || ch === ";")) { const nm = /^\s*([A-Z][A-Z0-9_]*)/.exec(entry); if (nm) declaredHere.add(nm[1]); entry = ""; if (ch === ";") first = false; }
      else if (depth > 0) entry += ch;
    }
    const nm = /^\s*([A-Z][A-Z0-9_]*)/.exec(entry); if (nm) declaredHere.add(nm[1]);
  }
  const wildPkgSymbols = (pk) => new Set([...(declByPkg.get(pk)?.values() ?? [])].map((d) => d.name));
  const idRe = /(^|[^\w.@])([A-Z][A-Za-z0-9_]*)\b/gm;
  const reported = new Set();
  for (const m of code.matchAll(idRe)) {
    const id = m[2];
    if (reported.has(id)) continue;
    if (declaredHere.has(id) || importedSimple.has(id) || samePkgNames.has(id) || KOTLIN_DEFAULT_TYPES.has(id)) continue;
    if (wildcards.some((w) => wildPkgSymbols(w).has(id))) continue;
    // all-caps constants referenced via companion/object members are preceded by '.', so they are skipped above
    const lineIdx = code.slice(0, m.index).split("\n").length;
    const lineText = code.split("\n")[lineIdx - 1];
    if (/^\s*(package|import)\b/.test(lineText)) continue;
    reported.add(id);
    err(file, `line ${lineIdx}: unresolved identifier '${id}'`);
  }

  // 4) repo top-level functions/vals used from another package without import
  for (const [name, defs] of repoSymbols) {
    if (defs.every((d) => d.pkg === pkg)) continue;
    if (/^[A-Z]/.test(name)) continue; // handled by (3)
    if (importedSimple.has(name)) continue;
    if (defs.some((d) => d.pkg === pkg)) continue;
    if (wildcards.some((w) => defs.some((d) => d.pkg === w))) continue;
    const isFun = defs.every((d) => d.kind === "fun");
    const usage = isFun
      ? new RegExp(`(?:^|[^\\w.])${name}\\s*\\(|\\.${name}\\s*\\(`)
      : new RegExp(`(?:^|[^\\w.])${name}\\b(?!\\s*=[^=])`);
    if (usage.test(code) && !new RegExp(`\\b(?:val|var|fun)\\s+${name}\\b`).test(code) && !new RegExp(`\\b${name}\\s*:`).test(code)) {
      // extension funs on PasteItem etc. are called with '.'; plain use of a lambda param with same name is rare here
      if (!(isFun && defs.some((d) => d.file === file))) {
        warn(file, `references repo symbol '${name}' (${defs[0].pkg}) without import`);
      }
    }
  }
}

// ───────────────────────── UniSyncBridge signature check ─────────────────────────
const bridgeFile = join(ktRoot, "org/unisync/android/nativebridge/UniSyncBridge.kt");
const bridgeSrc = files.get(bridgeFile)?.code ?? "";
const bridgeFns = new Map();
{
  const objStart = bridgeSrc.indexOf("object UniSyncBridge");
  const body = bridgeSrc.slice(objStart);
  for (const m of body.matchAll(/^ {4}(?:internal )?fun\s+(\w+)\s*\(([^)]*)\)/gm)) {
    const params = m[2].split(",").map((s) => s.trim()).filter(Boolean).map((p) => {
      const [nm, rest] = [p.split(":")[0].trim(), p];
      return { name: nm, optional: /=/.test(rest) };
    });
    bridgeFns.set(m[1], params);
  }
  for (const m of body.matchAll(/^\s{4}(?:val|var)\s+(\w+)/gm)) bridgeFns.set(`prop:${m[1]}`, []);
}

function splitTopLevel(s) {
  const out = [];
  let depth = 0, cur = "";
  for (const ch of s) {
    if ("([{<".includes(ch) && ch !== "<") depth++;
    if (")]}".includes(ch)) depth--;
    if (ch === "," && depth === 0) { out.push(cur); cur = ""; } else cur += ch;
  }
  if (cur.trim()) out.push(cur);
  return out.map((x) => x.trim()).filter(Boolean);
}

let bridgeCalls = 0;
for (const info of files.values()) {
  if (info.file === bridgeFile) continue;
  const code = info.code;
  for (const m of code.matchAll(/\bUniSyncBridge\.(\w+)/g)) {
    const name = m[1];
    const after = code.slice(m.index + m[0].length);
    if (!after.startsWith("(")) {
      if (!bridgeFns.has(`prop:${name}`)) err(info.file, `UniSyncBridge.${name} is not a known property`);
      continue;
    }
    const params = bridgeFns.get(name);
    if (!params) { err(info.file, `UniSyncBridge.${name}(...) does not exist`); continue; }
    bridgeCalls++;
    // extract balanced arg list
    let depth = 0, end = -1;
    for (let k = 0; k < after.length; k++) {
      if (after[k] === "(") depth++;
      else if (after[k] === ")") { depth--; if (depth === 0) { end = k; break; } }
    }
    const args = splitTopLevel(after.slice(1, end));
    const positional = args.filter((a) => !/^\w+\s*=(?!=)/.test(a)).length;
    const named = args.filter((a) => /^\w+\s*=(?!=)/.test(a)).map((a) => a.split("=")[0].trim());
    const required = params.filter((p) => !p.optional).length;
    for (const nm of named) if (!params.some((p) => p.name === nm)) err(info.file, `UniSyncBridge.${name}: unknown named arg '${nm}'`);
    const total = positional + named.length;
    if (total > params.length) err(info.file, `UniSyncBridge.${name}: ${total} args, max ${params.length}`);
    const providedNames = new Set(named);
    const missing = params.filter((p, idx) => !p.optional && idx >= positional && !providedNames.has(p.name));
    if (missing.length) err(info.file, `UniSyncBridge.${name}: missing required arg(s) ${missing.map((p) => p.name).join(", ")}`);
    if (positional < required && missing.length === 0) { /* satisfied by named args */ }
  }
}

// ───────────────────────── Design-token parity ─────────────────────────
const tokens = JSON.parse(readFileSync(join(repoRoot, "design/tokens.json"), "utf8"));
function parseTokenColorKey(raw) {
  if (typeof raw !== "string") return null;
  if (raw === "transparent") return "000000:00";
  const rgba = /^rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([0-9.]+)\s*\)$/i.exec(raw);
  if (rgba) {
    const rgb = [rgba[1], rgba[2], rgba[3]]
      .map((n) => Math.max(0, Math.min(255, Number(n))).toString(16).padStart(2, "0"))
      .join("")
      .toUpperCase();
    const alpha = Math.max(0, Math.min(255, Math.round(Number(rgba[4]) * 255)))
      .toString(16)
      .padStart(2, "0")
      .toUpperCase();
    return `${rgb}:${alpha}`;
  }
  if (/^#[0-9A-Fa-f]{6}$/.test(raw)) return raw.slice(1).toUpperCase();
  if (/^#[0-9A-Fa-f]{8}$/.test(raw)) return `${raw.slice(1, 7).toUpperCase()}:${raw.slice(7).toUpperCase()}`;
  return null;
}
const ANDROID_EXCLUDED_TOKEN_PATH =
  /(\.shadow\.|\.(signal|deviceTint)\.|^color\.(dark|light)\.surface\.(void|bar|rowHover|rowActive)$|^color\.(dark|light)\.contentType\.otp$|^brand\.gradient\.warm$)/;
const tokenBag = new Map();
(function collect(o, path = "") {
  if (typeof o === "string") {
    if (/^(color|accent\.palettes|brand\.gradient)/.test(path) && !ANDROID_EXCLUDED_TOKEN_PATH.test(path)) {
      const key = parseTokenColorKey(o);
      if (key) tokenBag.set(key, (tokenBag.get(key) ?? 0) + 1);
    }
  } else if (o && typeof o === "object") {
    for (const [k, v] of Object.entries(o)) collect(v, path ? `${path}.${k}` : k);
  }
})(tokens);

const paletteFile = join(ktRoot, "org/unisync/android/ui/theme/UniSyncPalette.kt");
let paletteCount = 0;
{
  const src = readFileSync(paletteFile, "utf8");
  const bag = new Map();
  for (const m of src.matchAll(/\bc\(0x([0-9A-F]{6})\)/g)) { bag.set(m[1], (bag.get(m[1]) ?? 0) + 1); paletteCount++; }
  for (const m of src.matchAll(/\bca\(0x([0-9A-F]{6}),\s*0x([0-9A-F]{2})\)/g)) { const k = `${m[1]}:${m[2]}`; bag.set(k, (bag.get(k) ?? 0) + 1); paletteCount++; }
  for (const [k, v] of tokenBag) if (bag.get(k) !== v) err(paletteFile, `token ${k} appears ${v}x in tokens.json but ${bag.get(k) ?? 0}x in UniSyncPalette.kt`);
  for (const [k, v] of bag) if (!tokenBag.has(k)) err(paletteFile, `hex ${k} in UniSyncPalette.kt is not in tokens.json`);
}
// Verify the Android-only Wave 2 neutrals independently of the locked generated palette.
// Each value is allowed only for its named role in this exact file.
const neutralFile = join(ktRoot, "org/unisync/android/ui/theme/PaperGraphite.kt");
const neutralRoles = {
  PaperCanvas: "FFF6F5F2", PaperCard: "FFFFFFFF", PaperWell: "FFEEEDE9", PaperInk: "FF14161A",
  GraphiteCanvas: "FF111317", GraphiteCard: "FF191C22", GraphiteWell: "FF22262F", GraphiteInk: "FFF2F4F8",
};
const neutralSource = readFileSync(neutralFile, "utf8");
const verifiedNeutrals = new Set();
for (const [role, hex] of Object.entries(neutralRoles)) {
  const declaration = new RegExp(`^\\s*val ${role} = Color\\(0x${hex}\\)\\s*$`, "m").exec(neutralSource);
  if (!declaration) err(neutralFile, `expected ${role} to be 0x${hex}`);
  else verifiedNeutrals.add(declaration.index + declaration[0].indexOf("0x"));
}
// Raw color literals outside the generated palette must be whitelisted (brand-white QR plate, tokens used verbatim).
const ALLOWED_LITERALS = new Set(["FFFFFFFF", "FF0B0D12", "FF17191E"]);
for (const info of files.values()) {
  if (info.file === paletteFile) continue;
  for (const m of info.raw.matchAll(/0x([0-9A-Fa-f]{8})\b/g)) {
    if (info.file === neutralFile && verifiedNeutrals.has(m.index)) continue;
    if (!ALLOWED_LITERALS.has(m[1].toUpperCase())) warn(info.file, `raw color literal 0x${m[1]} (not a design token)`);
  }
}
// Launcher art follows the packaged app icon independently of the UI theme.
const launcherSvg = readFileSync(join(repoRoot, "assets/icon.svg"), "utf8");
const gradient = launcherSvg.match(/<linearGradient id="us-bg"[^>]*>([\s\S]*?)<\/linearGradient>/)?.[1] ?? "";
const stops = [...gradient.matchAll(/stop-color="#([0-9a-f]{6})"/gi)].map(m => m[1].toUpperCase());
// Adaptive icons reserve 18 dp on each side of a 108 dp layer for masking and motion.
// The full 512-unit brand artwork belongs in the middle 72 dp, including on round launchers.
const foreground = join(resDir, "drawable/ic_launcher_foreground.xml");
const layer = readFileSync(foreground, "utf8");
const numberAttr = (name, fallback = NaN) => {
  const value = layer.match(new RegExp('android:' + name + '="([^"]+)"'))?.[1];
  return value == null ? fallback : Number(value);
};
for (const [axis, size] of [["X", "Width"], ["Y", "Height"]]) {
  const viewport = numberAttr("viewport" + size);
  const artwork = 512 * numberAttr("scale" + axis, 1);
  if (artwork !== viewport * 2 / 3 || numberAttr("translate" + axis, 0) !== viewport / 6) {
    err(foreground, "center the complete brand artwork within the adaptive icon mask");
  }
}
// XML brand colors
for (const f of xmlFiles) {
  const s = readFileSync(f, "utf8");
  if (f.endsWith("ic_launcher_background.xml")) {
    const colors = [...s.matchAll(/android:color="#FF([0-9a-f]{6})"/gi)].map(m => m[1].toUpperCase());
    if (!stops.length || colors.join() !== stops.join()) err(f, "launcher gradient must match assets/icon.svg");
    continue;
  }
  const canvasRole = f === join(resDir, "values/colors.xml") ? "PaperCanvas"
    : f === join(resDir, "values-night/colors.xml") ? "GraphiteCanvas" : null;
  const canvas = canvasRole
    ? /<color name="unisync_canvas">#([0-9A-Fa-f]{8})<\/color>/.exec(s) : null;
  if (canvasRole && canvas?.[1].toUpperCase() !== neutralRoles[canvasRole]) {
    err(f, `startup canvas must match ${canvasRole}`);
  }
  for (const m of s.matchAll(/#([0-9A-Fa-f]{6,8})\b/g)) {
    if (canvas && m.index === canvas.index + canvas[0].indexOf("#")) continue;
    const hex = m[1].toUpperCase();
    const rgb = hex.length === 8 ? hex.slice(2) : hex;
    if (/^(FFFFFF|000000)$/.test(rgb)) continue;
    if (!tokenBag.has(rgb)) err(f, `color #${hex} is not in tokens.json`);
  }
}

// ───────────────────────── Resource + manifest references ─────────────────────────
const resNames = new Map(); // type -> Set(name)
function addRes(type, name) { if (!resNames.has(type)) resNames.set(type, new Set()); resNames.get(type).add(name); }
for (const f of [...xmlFiles.filter(f => f.startsWith(resDir + sep)), ...walk(resDir, ".png")]) {
  const rel = relative(resDir, f).split(sep);
  const folder = rel[0].replace(/-.*$/, "");
  const base = rel[rel.length - 1].replace(/\.(xml|png)$/, "");
  if (["drawable", "mipmap", "xml", "layout"].includes(folder)) addRes(folder, base);
  if (folder === "values") {
    const s = readFileSync(f, "utf8");
    for (const m of s.matchAll(/<(string|color|style|dimen|integer|bool)\s+name="([^"]+)"/g)) addRes(m[1], m[2].replace(/\./g, "_"));
    for (const m of s.matchAll(/<style\s+name="([^"]+)"/g)) addRes("style", m[1]);
  }
}
const refSources = [...xmlFiles.map((f) => [f, readFileSync(f, "utf8")]), ...[...files.values()].map((i) => [i.file, i.raw])];
for (const [f, s] of refSources) {
  for (const m of s.matchAll(/@(drawable|mipmap|color|string|style|xml)\/([\w.]+)/g)) {
    const [, type, name] = m;
    if (!resNames.get(type)?.has(name.replace(/\./g, "_")) && !resNames.get(type)?.has(name)) err(f, `unresolved resource @${type}/${name}`);
  }
  for (const m of s.matchAll(/(?<![\w.])R\.(drawable|mipmap|color|string|style|xml)\.(\w+)/g)) {
    if (!resNames.get(m[1])?.has(m[2])) err(f, `unresolved resource R.${m[1]}.${m[2]}`);
  }
  if (f.endsWith("AndroidManifest.xml")) {
    for (const m of s.matchAll(/android:name="(\.[\w.]+)"/g)) {
      const cls = m[1].slice(1).replace(/\./g, "/");
      if (!existsSync(join(ktRoot, "org/unisync/android", `${cls}.kt`))) err(f, `manifest class ${m[1]} has no matching .kt file`);
    }
  }
}
// XML adaptive icon references
for (const f of walk(join(resDir), ".xml")) {
  const s = readFileSync(f, "utf8");
  if (/<adaptive-icon/.test(s) && !/<foreground/.test(s)) err(f, "adaptive-icon without <foreground>");
  if (/<vector/.test(s) && /<(defs|filter|mask|clipPath|linearGradient)\b/.test(s.replace(/<aapt:attr[\s\S]*?<\/aapt:attr>/g, ""))) err(f, "unsupported SVG tag in VectorDrawable");
}

// ───────────────────────── ProGuard + JNI parity ─────────────────────────
const proguardFile = join(androidRoot, "app/proguard-rules.pro");
if (!existsSync(proguardFile)) {
  err(proguardFile, "missing app/proguard-rules.pro for R8 release builds");
}

let jniChecked = 0;
const ffiRustFile = join(repoRoot, "crates/unisync-ffi/src/lib.rs");
if (existsSync(ffiRustFile)) {
  const rustSrc = readFileSync(ffiRustFile, "utf8");
  const kotlinExternals = new Set();
  for (const m of bridgeSrc.matchAll(/\bexternal\s+fun\s+(\w+)\s*\(/g)) {
    kotlinExternals.add(m[1]);
  }
  const rustJni = new Set();
  for (const m of rustSrc.matchAll(/\bJava_org_unisync_android_nativebridge_UniSyncBridge_(\w+)\s*\(/g)) {
    rustJni.add(m[1]);
  }
  jniChecked = kotlinExternals.size;
  for (const fn of kotlinExternals) {
    if (!rustJni.has(fn)) {
      warn(bridgeFile, `JNI external fun '${fn}' has no matching Rust symbol in crates/unisync-ffi/src/lib.rs`);
    }
  }
  for (const fn of rustJni) {
    if (!kotlinExternals.has(fn)) {
      warn(bridgeFile, `Rust JNI symbol '${fn}' in crates/unisync-ffi/src/lib.rs has no Kotlin external fun`);
    }
  }
}

// ───────────────────────── Report ─────────────────────────
const kt = [...files.values()];
console.log(`Kotlin files: ${kt.length}  (lines: ${kt.map((i) => i.lines).reduce((a, b) => a + b, 0)})`);
for (const i of kt.sort((a, b) => b.lines - a.lines)) {
  console.log(`  ${String(i.lines).padStart(4)}  ${relative(androidRoot, i.file)}${i.lines > 400 ? "  <-- large" : ""}`);
}
console.log(`XML files parsed: ${xmlFiles.length}`);
console.log(`Palette color tokens verified against tokens.json: ${paletteCount} (distinct ${tokenBag.size})`);
console.log(`UniSyncBridge call sites checked: ${bridgeCalls}`);
console.log(`JNI external fun parity checked against unisync-ffi: ${jniChecked}`);
console.log(`Warnings: ${warnings.length}`);
for (const w of warnings) console.log(`  warn: ${w}`);
console.log(`Errors: ${errors.length}`);
for (const e of errors) console.log(`  ERROR: ${e}`);
process.exit(errors.length ? 1 : 0);
