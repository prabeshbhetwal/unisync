const fs = require("fs");

const raw = fs.readFileSync(0, "utf8");
const input = JSON.parse(raw);
const text = (input.text || "").trim();

try {
  const parsed = JSON.parse(text);
  const formatted = JSON.stringify(parsed, null, 2);
  process.stdout.write(
    JSON.stringify({
      action: "replaceClipboard",
      text: formatted,
    })
  );
} catch (err) {
  process.stdout.write(
    JSON.stringify({
      action: "notification",
      title: "JSON Pretty-Print",
      body: `Not valid JSON: ${err.message}`,
    })
  );
}
