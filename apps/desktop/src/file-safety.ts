import type { PasteItemDto } from "./types";

/** File types that run code when opened. They come from other devices, so they are only ever shown in their folder. */
const RUNNABLE = new Set([
  "exe", "com", "scr", "pif", "cpl", "msi", "msp", "msix", "msixbundle", "appx", "appxbundle", "appinstaller", "application", "gadget",
  "bat", "cmd", "ps1", "psm1", "psd1", "ps1xml", "vb", "vbs", "vbe", "js", "jse", "mjs", "cjs", "ws", "wsf", "wsh", "wsc", "sct", "hta",
  "lnk", "url", "scf", "inf", "reg", "chm", "hlp", "msc", "diagcab", "settingcontent-ms", "library-ms", "search-ms", "iso", "img", "vhd", "vhdx",
  "jar", "jnlp", "app", "pkg", "mpkg", "dmg", "command", "tool", "action", "workflow", "scpt", "scptd", "applescript", "osascript", "terminal", "webloc", "inetloc", "fileloc", "mobileconfig", "prefpane",
  "sh", "bash", "zsh", "csh", "ksh", "fish", "run", "bin", "elf", "appimage", "desktop", "deb", "rpm", "flatpakref", "flatpak", "snap",
  "py", "pyw", "pyc", "pyz", "rb", "pl", "php", "docm", "dotm", "xlsm", "xltm", "xlam", "xll", "pptm", "potm", "ppam", "ppsm", "sldm", "one", "slk", "iqy",
]);

export function isRunnableName(name: string): boolean {
  // Windows ignores dots and spaces at the end of a name.
  const clean = name.replace(/[.\s]+$/, "").toLowerCase();
  const dot = clean.lastIndexOf(".");
  return dot >= 0 && RUNNABLE.has(clean.slice(dot + 1).trim());
}

/** Whether opening this clip would start a program. A folder of files opens as a folder, which is safe. */
export function opensAsProgram(item: Pick<PasteItemDto, "file_name" | "file_entries">): boolean {
  const top = new Set(item.file_entries.map(entry => entry.relative_path.split(/[\\/]/)[0]));
  if (top.size > 1) return false;
  return [item.file_name, ...top].some(name => Boolean(name) && isRunnableName(name!));
}
