const fs = require("node:fs"),
  build = require("esbuild").buildSync;
const worker = fs.readFileSync(
  "node_modules/pdfjs-dist/build/pdf.worker.min.mjs",
  "utf8",
);
const fonts = "node_modules/pdfjs-dist/standard_fonts/";
const fontFiles = fs.readdirSync(fonts);
const js = build({
  entryPoints: ["studio.js"],
  bundle: true,
  write: false,
  minify: true,
  format: "esm",
  target: "es2022",
  define: {
    FONT_FILES: JSON.stringify(
      Object.fromEntries(
        fontFiles
          .filter((n) => !n.startsWith("LICENSE"))
          .map((n) => [n, fs.readFileSync(fonts + n, "base64")]),
      ),
    ),
    OCR_CODE: JSON.stringify(
      fs.readFileSync(
        "node_modules/tesseract.js-core/tesseract-core-lstm.wasm.js",
        "utf8",
      ) +
        "\n;\n" +
        fs.readFileSync("node_modules/tesseract.js/dist/worker.min.js", "utf8"),
    ),
    OCR_EN: JSON.stringify(
      fs
        .readFileSync(
          "node_modules/@tesseract.js-data/eng/4.0.0_best_int/eng.traineddata.gz",
        )
        .toString("base64"),
    ),
    WORKER_SOURCE: JSON.stringify(worker),
  },
}).outputFiles[0].text;
fs.mkdirSync("target/release", { recursive: true });
fs.writeFileSync(
  "target/release/studio.html",
  fs
    .readFileSync("studio.html", "utf8")
    .replace(
      "<!--bundle-->",
      () =>
        '<script type="module">' +
        js.replace(/<\/script/gi, "<\\/script") +
        "</script>",
    ),
);
const licenses = [
  "tesseract.js",
  "tesseract.js-core",
  "pdf-lib",
  "@pdf-lib/standard-fonts",
  "@pdf-lib/upng",
  "pako",
  "tslib",
  "pdfjs-dist",
  "fflate",
].map((n) => {
  const dir = "node_modules/" + n + "/",
    f = fs.readdirSync(dir).find((s) => /^licen[cs]e/i.test(s));
  if (!f) throw Error(n);
  return n + "\n" + fs.readFileSync(dir + f, "utf8");
});
for (const n of fontFiles.filter((n) => n.startsWith("LICENSE")))
  licenses.push(fs.readFileSync(fonts + n, "utf8"));
fs.writeFileSync("target/release/Studio-LICENSES.txt", licenses.join("\n\n"));
