import { office } from "./office.js";
import { createWorker } from "tesseract.js";
import { getDocument, GlobalWorkerOptions } from "pdfjs-dist/build/pdf.mjs";
import { PDFDocument } from "pdf-lib";
import { zipSync } from "fflate";
import { range, docx, xml } from "./formats.mjs";
GlobalWorkerOptions.workerSrc = URL.createObjectURL(
  new Blob([WORKER_SOURCE], { type: "text/javascript" }),
);
// Classic worker keeps PDF parsing in a separate thread on local file URLs.
const parser = new Worker(
  URL.createObjectURL(
    new Blob(
      [
        WORKER_SOURCE.replace("export{WorkerMessageHandler};", "").replaceAll(
          "import.meta.url",
          "self.location.href",
        ),
      ],
      { type: "text/javascript" },
    ),
  ),
);
parser.onerror = (e) => console.error("Parser worker", e.message, e.lineno);
GlobalWorkerOptions.workerPort = parser;
class StandardFontDataFactory {
  async fetch({ filename }) {
    return Uint8Array.from(atob(FONT_FILES[filename]), (c) => c.charCodeAt(0));
  }
}
const $ = (id) => document.getElementById(id),
  status = (s) => ($("status").textContent = s);
let pages = [],
  index = 0,
  undo = [],
  redo = [],
  used = 0,
  busy = false,
  cancel = false;
const selected = () => pages[index];
function check() {
  if (cancel) throw Error("Cancelled");
}
async function job(fn) {
  if (busy) return;
  busy = true;
  cancel = false;
  for (const e of document.querySelectorAll("button,select,input"))
    e.disabled = e.id !== "cancel";
  $("cancel").hidden = false;
  try {
    await fn();
  } catch (e) {
    status(e.message || "Unable to read file");
  } finally {
    busy = false;
    $("cancel").hidden = true;
    for (const e of document.querySelectorAll("button,select,input"))
      e.disabled = false;
    controls();
  }
}
function controls() {
  for (const id of [
    "ocr",
    "save",
    "apply",
    "rotate",
    "remove",
    "left",
    "right",
  ])
    $(id).disabled = !pages.length;
  $("undo").disabled = !undo.length;
  $("redo").disabled = !redo.length;
  $("left").disabled = index === 0;
  $("right").disabled = index >= pages.length - 1;
}
function commit(next, i) {
  undo.push({ pages, index });
  if (undo.length > 40) undo.shift();
  redo = [];
  pages = next;
  index = Math.max(0, Math.min(i, pages.length - 1));
  $("range").value = "";
}
function canvas(w, h) {
  if (!(w > 0 && h > 0 && w * h < 12e6 && w <= 8192 && h <= 8192))
    throw Error("Invalid or oversized page");
  const c = document.createElement("canvas");
  c.width = Math.ceil(w);
  c.height = Math.ceil(h);
  return c;
}
async function render(p) {
  check();
  let c;
  if (p.pdf) {
    const page = await p.pdf.getPage(p.n);
    const viewport = page.getViewport({
      scale: p.scale,
      rotation: page.rotate + p.turn,
    });
    c = canvas(viewport.width, viewport.height);
    await page.render({
      canvasContext: c.getContext("2d"),
      viewport,
      annotationMode: 0,
    }).promise;
    page.cleanup();
  } else {
    const img = p.img ? await createImageBitmap(p.img) : null;
    let w = img?.width || 1190,
      h = img?.height || 1684;
    try {
      c = p.turn % 180 ? canvas(h, w) : canvas(w, h);
      const ctx = c.getContext("2d");
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, c.width, c.height);
      ctx.save();
      ctx.translate(c.width / 2, c.height / 2);
      ctx.rotate((p.turn * Math.PI) / 180);
      ctx.translate(-w / 2, -h / 2);
      if (img) ctx.drawImage(img, 0, 0);
      else {
        ctx.fillStyle = "#151515";
        ctx.font = "24px Segoe UI";
        p.text
          .split("\n")
          .forEach((s, i) => ctx.fillText(s, 68, 90 + i * 34, w - 136));
      }
      ctx.restore();
    } finally {
      img?.close();
    }
  }
  if (p.note) {
    const ctx = c.getContext("2d");
    ctx.fillStyle = "#fff4b9";
    ctx.fillRect(0, c.height - 54, c.width, 54);
    ctx.fillStyle = "#242424";
    ctx.font = "24px Segoe UI";
    ctx.fillText(p.note, 15, c.height - 19, c.width - 30);
  }
  check();
  return c;
}
function zoom() {
  const c = $("paper"),
    z =
      parseInt($("zoom").value) / 100 ||
      Math.min(
        ($("stage").clientWidth - 44) / c.width,
        Math.max(320, $("stage").clientHeight - 44) / c.height,
      );
  c.style.width = Math.max(1, c.width * z) + "px";
}
async function draw() {
  $("pages").replaceChildren();
  $("count").textContent = "Pages · " + pages.length;
  $("welcome").hidden = !!pages.length;
  $("paper").hidden = !pages.length;
  $("note").value = selected()?.note || "";
  for (const [i, p] of pages.entries()) {
    const b = document.createElement("button");
    b.textContent = String(i + 1) + (p.label ? " · " + p.label : "");
    b.className = i === index ? "sel" : "";
    if (p.thumb) b.prepend(p.thumb);
    b.onclick = () =>
      job(async () => {
        index = i;
        await draw();
      });
    $("pages").append(b);
  }
  $("transcript").hidden = $("correct").hidden = selected()?.ocr === undefined;
  $("transcript").value = selected()?.ocr || "";
  if (!pages.length) return;
  $("paper").width = 0;
  const c = await render(selected()),
    el = $("paper");
  el.width = c.width;
  el.height = c.height;
  el.getContext("2d").drawImage(c, 0, 0);
  zoom();
  $("pages").children[index].scrollIntoView({ block: "nearest" });
}
async function thumb(p) {
  const c = await render(p),
    s = Math.min(110 / c.width, 142 / c.height),
    t = canvas(c.width * s, c.height * s);
  t.getContext("2d").drawImage(c, 0, 0, t.width, t.height);
  p.thumb = t;
  c.width = 0;
}
function readWord(b) {
  const d = new DOMParser().parseFromString(xml(b), "application/xml");
  if (d.querySelector("parsererror")) throw Error("Invalid Word content");
  return [...d.getElementsByTagNameNS("*", "p")]
    .map((p) =>
      [...p.getElementsByTagNameNS("*", "t")]
        .map((t) => t.textContent)
        .join(""),
    )
    .join("\n");
}
async function load(files) {
  const added = [],
    size = files.reduce((n, f) => n + f.size, 0);
  if (!files.length) return;
  if (size + used > 33554432 || files.length > 50)
    throw Error("Input limit reached. Clear workspace first.");
  for (const f of files) {
    check();
    status("Reading " + f.name);
    const b = new Uint8Array(await f.arrayBuffer()),
      ext = f.name.split(".").pop().toLowerCase();
    if (ext === "pdf") {
      if (String.fromCharCode(...b.slice(0, 5)) !== "%PDF-")
        throw Error("Invalid PDF");
      const pdf = await getDocument({
        StandardFontDataFactory,
        data: b,
        isEvalSupported: false,
        useWasm: false,
        disableFontFace: true,
        enableXfa: false,
        maxImageSize: 12000000,
        stopAtErrors: true,
      }).promise;
      if (pdf.numPages + added.length + pages.length > 50)
        throw Error("50 page limit");
      for (let n = 1; n <= pdf.numPages; n++) {
        const page = await pdf.getPage(n),
          v = page.getViewport({ scale: 1 });
        added.push({
          pdf,
          n,
          scale: Math.min(2, 3000 / Math.max(v.width, v.height)),
        });
      }
    } else if (["png", "jpg", "jpeg", "webp"].includes(ext)) {
      const bitmap = await createImageBitmap(f);
      const pixels = bitmap.width * bitmap.height;
      bitmap.close();
      if (pixels > 11000000) throw Error("Image exceeds 11 megapixels");
      added.push({ img: f, scale: 2 });
    } else if (["xlsx", "pptx"].includes(ext)) {
      for (const part of office(b, ext)) {
        const lines = part.text
          .replaceAll("\r", "")
          .split("\n")
          .flatMap((l) => l.match(/.{1,82}/gu) || [""]);
        for (let i = 0; i < lines.length; i += 44)
          added.push({
            ...part,
            text: lines.slice(i, i + 44).join("\n"),
            scale: 2,
          });
      }
    } else if (["txt", "md", "docx"].includes(ext)) {
      if (ext !== "docx" && b.length > 250000) throw Error("Text too large");
      const text =
        ext === "docx"
          ? readWord(b)
          : new TextDecoder("utf8", { fatal: true }).decode(b);
      if (!text.trim() || text.length > 250000 || text.includes("\0"))
        throw Error("No supported text");
      const lines = text
        .replaceAll("\r", "")
        .split("\n")
        .flatMap((l) => l.match(/.{1,82}/gu) || [""]);
      for (let i = 0; i < lines.length; i += 44)
        added.push({ text: lines.slice(i, i + 44).join("\n"), scale: 2 });
    } else throw Error("Unsupported file type");
    if (added.length + pages.length > 50) throw Error("50 page limit");
  }
  for (const [i, p] of added.entries()) {
    p.turn = 0;
    p.note = "";
    status("Preview " + (i + 1) + " of " + added.length);
    await thumb(p);
  }
  check();
  used += size;
  commit([...pages, ...added], pages.length);
  await draw();
  status("Added " + added.length + " pages");
}
async function textFor(p) {
  let s = p.text || "";
  if (p.ocr !== undefined) s = p.ocr;
  else if (p.pdf) {
    const page = await p.pdf.getPage(p.n),
      data = await page.getTextContent();
    for (const t of data.items) {
      s += (t.str || "") + (t.hasEOL ? "\n" : " ");
      if (s.length > 200000) throw Error("Too much text on page");
    }
  }
  return s.trim() + (p.note ? "\n" + p.note : "");
}
function download(data, name) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([data]));
  a.download = "DynoPill." + name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30000);
}
async function pdfOf(items) {
  const pdf = await PDFDocument.create();
  for (const p of items) {
    const c = await render(p),
      img = await pdf.embedJpg(await encode(c, "jpeg"));
    const width = c.width / p.scale,
      height = c.height / p.scale;
    pdf.addPage([width, height]).drawImage(img, { x: 0, y: 0, width, height });
    c.width = 0;
  }
  return pdf.save();
}
async function encode(c, type) {
  const b = await new Promise((resolve) =>
    c.toBlob(resolve, "image/" + type, 0.94),
  );
  if (!b || b.type !== "image/" + type) throw Error("Image format unavailable");
  return new Uint8Array(await b.arrayBuffer());
}
async function save() {
  const fmt = $("format").value,
    ids = range($("range").value, pages.length),
    items = ids.map((i) => pages[i]);
  let data,
    name = fmt.toLowerCase();
  status("Preparing " + fmt + "…");
  if (fmt === "CSV") {
    const p = selected();
    if (p.csv === undefined) throw Error("Select a spreadsheet page first");
    data = "\ufeff" + p.csv;
  } else if (["TXT", "Markdown", "DOCX", "HTML"].includes(fmt)) {
    const parts = [];
    for (const p of items) {
      check();
      parts.push(await textFor(p));
    }
    if (!parts.some((t) => t.trim()))
      throw Error("No text found. Scans need OCR.");
    if (parts.some((t) => !t.trim()))
      throw Error("Some pages contain no text. Select text pages only.");
    if (fmt === "Markdown") name = "md";
    const text = parts
      .map((t, i) =>
        fmt === "Markdown"
          ? "## Page " +
            (ids[i] + 1) +
            "\n\n" +
            t.replaceAll("<", "&lt;").replaceAll("[", "\\[")
          : t,
      )
      .join("\n\n");
    data =
      fmt === "DOCX"
        ? docx(text)
        : fmt === "HTML"
          ? '<!doctype html><meta charset="utf-8"><pre>' +
            text.replaceAll("&", "&amp;").replaceAll("<", "&lt;") +
            "</pre>"
          : text;
  } else if (fmt === "PDF") data = await pdfOf(items);
  else {
    const out = {},
      split = fmt === "Split PDF";
    let total = 0;
    if (split) name = "pdf";
    for (const [i, p] of items.entries()) {
      status("Exporting " + (i + 1) + " of " + items.length);
      data = split ? await pdfOf([p]) : await encode(await render(p), name);
      total += data.length;
      if (total > 128e6) throw Error("Output too large • export fewer pages");
      out["Page-" + (ids[i] + 1) + "." + name] = data;
    }
    if (items.length > 1) {
      data = zipSync(out, { level: 0 });
      name = "zip";
    }
  }
  check();
  download(data, name);
  status("Export sent to browser downloads");
}
for (const id of ["add", "browse"]) $(id).onclick = () => $("files").click();
$("files").onchange = (e) => {
  const files = [...e.target.files];
  e.target.value = "";
  job(() => load(files));
};
window.ondragover = (e) => e.preventDefault();
window.ondrop = (e) => {
  e.preventDefault();
  const f = [...e.dataTransfer.files];
  job(() => load(f));
};
$("cancel").onclick = () => {
  cancel = true;
  status("Stopping after current operation…");
};
$("ocr").onclick = () =>
  job(async () => {
    status("Reading English text locally…");
    const url = URL.createObjectURL(
      new Blob(
        [
          "self.addEventListener('message', e=>{if(e.data.action==='initialize')e.data.payload.langs='eng'});",
          OCR_CODE,
        ],
        { type: "text/javascript" },
      ),
    );
    let worker;
    try {
      const data = Uint8Array.from(atob(OCR_EN), (c) => c.charCodeAt(0));
      worker = await createWorker([{ code: "eng", data }], 1, {
        workerPath: url,
        workerBlobURL: false,
        cacheMethod: "none",
        errorHandler: (e) => status(String(e)),
      });
      check();
      const result = await worker.recognize($("paper"));
      check();
      const next = pages.slice();
      next[index] = { ...selected(), ocr: result.data.text };
      commit(next, index);
      await draw();
      status(
        "OCR confidence " +
          result.data.confidence +
          "% · Review before exporting text",
      );
    } finally {
      if (worker) await worker.terminate();
      URL.revokeObjectURL(url);
    }
  });
$("correct").onclick = () =>
  job(async () => {
    const next = pages.slice();
    next[index] = { ...selected(), ocr: $("transcript").value };
    commit(next, index);
    await draw();
    status("Text updated for TXT, DOCX and Markdown");
  });
$("save").onclick = () => job(save);
$("reset").onclick = () => {
  if (confirm("Discard this workspace and undo history?")) location.reload();
};
$("zoom").onchange = zoom;
window.onresize = zoom;
for (const id of ["left", "right", "remove", "rotate", "apply", "undo", "redo"])
  $(id).onclick = () =>
    job(async () => {
      if (id === "undo" || id === "redo") {
        const from = id === "undo" ? undo : redo,
          to = id === "undo" ? redo : undo;
        to.push({ pages, index });
        ({ pages, index } = from.pop());
        $("range").value = "";
      } else {
        let next = pages.slice(),
          i = index;
        if (id === "remove") next.splice(i, 1);
        else if (id === "left" || id === "right") {
          i += id === "left" ? -1 : 1;
          [next[i], next[index]] = [next[index], next[i]];
        } else {
          const p = (next[i] = { ...selected() });
          if (id === "rotate") p.turn = (p.turn + 90) % 360;
          else p.note = $("note").value;
          await thumb(p);
        }
        commit(next, i);
      }
      await draw();
      status("Workspace updated");
    });
controls();
