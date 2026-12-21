import { zipSync, strToU8 } from "fflate";
import { chromium } from "playwright-core";
import { PDFDocument } from "pdf-lib";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { docx, xml, range } from "./formats.mjs";
assert.deepEqual(range("1-2,4", 4), [0, 1, 3]);
assert.throws(() => range("4-1", 4));
assert.match(xml(docx("a & b")), /a &amp; b/);
const browser = await chromium.launch({
  channel: "chrome",
  headless: true,
  chromiumSandbox: true,
});
try {
  const p = await browser.newPage(),
    remote = [],
    errors = [];
  p.on("console", (m) => console.log(m.text().slice(0, 160)));
  p.on("pageerror", (e) => {
    errors.push(e.message);
    console.log(e.stack);
  });
  p.on("request", (r) => {
    if (/^https?:/.test(r.url())) remote.push(r.url());
  });
  p.setDefaultTimeout(8000);
  await p.goto(pathToFileURL("target/release/studio.html").href);
  const pdf = await PDFDocument.create();
  pdf.addPage([400, 500]).drawText("Test page");
  await p.setInputFiles("#files", [
    {
      name: "input.pdf",
      mimeType: "application/pdf",
      buffer: Buffer.from(await pdf.save()),
    },
    {
      name: "word.docx",
      mimeType: "application/octet-stream",
      buffer: Buffer.from(docx("Second page")),
    },
  ]);
  await p.waitForSelector("#cancel[hidden]", { state: "attached" });
  console.log(await p.textContent("#status"));
  assert.equal(await p.locator("#pages button").count(), 2);
  for (const id of ["rotate", "right", "undo", "redo", "remove", "undo"])
    await p.click("#" + id);
  for (const fmt of [
    "PDF",
    "DOCX",
    "Markdown",
    "Split PDF",
    "PNG",
    "JPEG",
    "WebP",
    "TXT",
    "HTML",
  ]) {
    await p.selectOption("#format", fmt);
    const [d] = await Promise.all([
      p.waitForEvent("download"),
      p.click("#save"),
    ]);
    const data = await readFile(await d.path());
    assert(data.length > 10);
    if (fmt === "PDF") {
      const result = await PDFDocument.load(data);
      assert.equal(result.getPageCount(), 2);
      assert.equal(result.getPage(1).getWidth(), 500);
    }
    if (fmt === "TXT")
      assert.match(data.toString(), /Second page[\s\S]*Test page/);
    console.log(fmt, data.length);
  }
  await p.locator("#pages button").first().click();
  await p.click("#ocr");
  await p.waitForSelector("#transcript", { timeout: 10000 });
  console.log("OCR", await p.textContent("#status"));
  assert.match(await p.inputValue("#transcript"), /Second page/i);
  await p.setInputFiles("#files", [
    {
      name: "table.xlsx",
      mimeType: "application/octet-stream",
      buffer: Buffer.from(
        zipSync({
          "xl/worksheets/sheet1.xml": strToU8(
            '<worksheet><row><c r="A1"><v>45</v></c><c r="C1" t="inlineStr"><is><t>=test</t></is></c></row></worksheet>',
          ),
        }),
      ),
    },
  ]);
  await p.waitForSelector("#cancel[hidden]", { state: "attached" });
  await p.selectOption("#format", "CSV");
  const [sheet] = await Promise.all([
    p.waitForEvent("download"),
    p.click("#save"),
  ]);
  assert.match(await readFile(await sheet.path(), "utf8"), /"45","","'=test"/);
  await p.setInputFiles("#files", [
    {
      name: "sample.pptx",
      mimeType: "application/octet-stream",
      buffer: Buffer.from(
        zipSync({
          "ppt/slides/slide1.xml": strToU8(
            "<slide><p><t>Slide content</t></p></slide>",
          ),
        }),
      ),
    },
  ]);
  await p.waitForSelector("#cancel[hidden]", { state: "attached" });
  assert.equal(await p.locator("#pages button").count(), 4);
  await p.selectOption("#format", "TXT");
  await p.fill("#range", "4");
  const [slides] = await Promise.all([
    p.waitForEvent("download"),
    p.click("#save"),
  ]);
  assert.equal(await readFile(await slides.path(), "utf8"), "Slide content");
  assert.deepEqual(errors, []);
  assert.deepEqual(remote, []);
} finally {
  await browser.close();
}
