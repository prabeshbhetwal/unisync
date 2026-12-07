const fs = require('fs');
const path = require('path');
const root = path.resolve(__dirname, '../..');
const dir = path.join(__dirname, 'UniSyncIOS');
const tokens = JSON.parse(fs.readFileSync(path.join(root, 'design/tokens.json'), 'utf8'));
const files = fs.readdirSync(dir).filter(f => f.endsWith('.swift'));
let errors = [];
let declarations = new Map();
function scan(file, input) {
  let stack = [], i = 0, line = 1, state = 'code', commentDepth = 0;
  while (i < input.length) {
    const ch = input[i], next = input[i+1];
    if (ch === '\n') line++;
    if (state === 'line') { if (ch === '\n') state = 'code'; i++; continue; }
    if (state === 'block') { if (ch === '/' && next === '*') { commentDepth++; i+=2; } else if (ch === '*' && next === '/') { if (--commentDepth === 0) state = 'code'; i+=2; } else i++; continue; }
    if (state === 'string') { if (ch === '\\') { i+=2; continue; } if (ch === '"') state = 'code'; i++; continue; }
    if (state === 'raw') { if (ch === '"' && next === '#') { state = 'code'; i+=2; } else i++; continue; }
    if (ch === '/' && next === '/') { state = 'line'; i+=2; continue; }
    if (ch === '/' && next === '*') { state = 'block'; commentDepth = 1; i+=2; continue; }
    if (ch === '#' && next === '"') { state = 'raw'; i+=2; continue; }
    if (ch === '"') { state = 'string'; i++; continue; }
    if ('([{'.includes(ch)) stack.push([ch, line]);
    if (')]}'.includes(ch)) { const open = stack.pop(); if (!open || '([{'.indexOf(open[0]) !== ')]}'.indexOf(ch)) errors.push(`${file}:${line}: unmatched ${ch}`); }
    i++;
  }
  if (stack.length || !['code','line'].includes(state)) errors.push(`${file}: unclosed delimiter or ${state}`);
  for (const match of input.matchAll(/^(?:(?:@MainActor|@main)\s+)?(?:public\s+)?(?:final\s+)?(?:struct|class|enum|protocol)\s+(\w+)/gm)) {
    if (declarations.has(match[1])) errors.push(`${file}: duplicate top-level ${match[1]} (${declarations.get(match[1])})`);
    declarations.set(match[1], file);
  }
}
for (const file of files) scan(file, fs.readFileSync(path.join(dir, file), 'utf8'));
const theme = fs.readFileSync(path.join(dir, 'UniSyncTheme.swift'), 'utf8');
function flatten(obj, prefix = '') { return Object.entries(obj).flatMap(([k,v]) => typeof v === 'string' && /^#[0-9A-F]{6,8}$/.test(v) ? [[prefix+k,v]] : v && typeof v === 'object' ? flatten(v,prefix+k+'.') : []); }
for (const mode of ['dark','light']) {
  const section = theme.split(`static let ${mode}:`)[1]?.split('    ]')[0] || '';
  for (const [key, value] of flatten(tokens.color[mode])) if (!section.includes(`"${key}": "${value}"`)) errors.push(`theme ${mode}.${key} mismatch`);
}
const accents = theme.split('static let accents:')[1]?.split('    static func color')[0] || '';
for (const [name, modes] of Object.entries(tokens.accent.palettes)) {
  const section = accents.split(`        "${name}": [`)[1]?.split('\n        ],')[0] || '';
  for (const [mode, values] of Object.entries(modes)) {
    const sub = section.split(`            "${mode}": [`)[1]?.split('\n            ],')[0] || '';
    for (const [key, value] of Object.entries(values)) if (!sub.includes(`"${key}": "${value}"`)) errors.push(`accent ${name}.${mode}.${key} mismatch`);
  }
}
const known = new Set([...flatten(tokens.color.dark), ...flatten(tokens.color.light), ...Object.values(tokens.accent.palettes).flatMap(m => Object.values(m).flatMap(Object.values))].map(x => Array.isArray(x) ? x[1] : x));
for (const value of theme.match(/#[0-9A-F]{6,8}\b/g) || []) if (!known.has(value)) errors.push(`unexpected theme hex ${value}`);
for (const name of ['UniSyncApp','UniSyncAppearance','UniSyncIOSBridge','UniSyncStore','PasteItem','CircleStatus','CirclePairingView','ClipboardFeedView','SettingsView','RootTabView','OnboardingView','PasteDetailSheet','KeyboardExtensionView','ShareSheetView']) if (!declarations.has(name)) errors.push(`missing declaration ${name}`);
if (errors.length) { console.error(errors.join('\n')); process.exit(1); }
console.log(`Static checks passed: ${files.length} Swift files; delimiters, duplicate top-level types, expected declarations, and all theme/accent token values.`);
console.log('This is not a Swift compiler, API availability check, symbol resolver, or runtime test.');
