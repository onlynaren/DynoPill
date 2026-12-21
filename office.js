import { unzipSync, strFromU8 } from "fflate";
const tags = (e, n) => [...e.getElementsByTagNameNS("*", n)];
function parts(b, ext) {
  let bytes = 0;
  const entries = unzipSync(b, {
    filter: (f) => {
      if (
        !(
          ext === "pptx"
            ? /^ppt\/slides\/slide\d+\.xml$/
            : /^xl\/(workbook|sharedStrings|worksheets\/sheet\d+)\.xml$/
        ).test(f.name)
      )
        return false;
      bytes += f.originalSize;
      if (bytes > 5e6 || f.originalSize === 0)
        throw Error("Office content too large");
      return true;
    },
  });
  const out = {};
  for (const [k, v] of Object.entries(entries)) {
    const xml = strFromU8(v);
    if (/<!DOCTYPE|<!ENTITY/i.test(xml)) throw Error("Unsupported XML");
    const d = new DOMParser().parseFromString(xml, "application/xml");
    if (d.querySelector("parsererror")) throw Error("Invalid XML");
    out[k] = d;
  }
  return out;
}
function csv(s) {
  return (
    '"' + (/^\s*[=@+\-]/.test(s) ? "'" : "") + s.replaceAll('"', '""') + '"'
  );
}
export function office(b, ext) {
  const docs = parts(b, ext);
  const keys = Object.keys(docs)
    .filter((k) => /\d+\.xml$/.test(k))
    .sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  if (!keys.length || keys.length > 50)
    throw Error("Expected 1–50 slides or sheets");
  if (ext === "pptx")
    return keys.map((k) => ({
      text: tags(docs[k], "p")
        .map((p) =>
          tags(p, "t")
            .map((t) => t.textContent)
            .join(""),
        )
        .join("\n"),
    }));
  const strings = docs["xl/sharedStrings.xml"]
    ? tags(docs["xl/sharedStrings.xml"], "si").map((e) => e.textContent)
    : [];
  return keys.map((k) => {
    const rows = tags(docs[k], "row").map((row) => {
      const values = [];
      for (const cell of tags(row, "c")) {
        const ref = cell.getAttribute("r")?.match(/^[A-Z]+/)?.[0];
        const index = ref
          ? [...ref].reduce((n, c) => 26 * n + c.charCodeAt(0) - 64, 0) - 1
          : values.length;
        if (index > 255) throw Error("Over 256 columns");
        const type = cell.getAttribute("t");
        const v = tags(cell, "v")[0]?.textContent ?? "";
        values[index] =
          type === "s"
            ? strings[Number(v)] || ""
            : type === "inlineStr"
              ? cell.textContent
              : v;
      }
      return Array.from(values, (s) => s || "");
    });
    const data = rows.map((r) => r.map(csv).join(",")).join("\r\n");
    if (data.length > 250000) throw Error("Sheet too large");
    return {
      text: rows.map((r) => r.join("   ")).join("\n"),
      csv: data,
      label: k.split("/").pop().replace(".xml", ""),
    };
  });
}
