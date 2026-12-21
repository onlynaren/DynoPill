import { zipSync, strToU8, unzipSync, strFromU8 } from "fflate";
export function range(s, n) {
  if (!s.trim()) return Array.from({ length: n }, (_, i) => i);
  const out = new Set();
  for (const p of s.split(",")) {
    if (!/^\d+(-\d+)?$/.test(p.trim())) throw Error("Enter pages like 1-3, 5");
    const [a, b = a] = p.trim().split("-").map(Number);
    if (a < 1 || b < a || b > n) throw Error("Page range outside document");
    for (let i = a; i <= b; i++) out.add(i - 1);
  }
  return [...out];
}
export function docx(text) {
  const body = text
    .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f]/g, "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .split("\n")
    .map(
      (s) => '<w:p><w:r><w:t xml:space="preserve">' + s + "</w:t></w:r></w:p>",
    )
    .join("");
  return zipSync({
    "[Content_Types].xml": strToU8(
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
    ),
    "_rels/.rels": strToU8(
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
    ),
    "word/document.xml": strToU8(
      '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>' +
        body +
        "</w:body></w:document>",
    ),
  });
}
export function xml(bytes) {
  let seen = false;
  const parts = unzipSync(bytes, {
    filter: (f) => {
      if (f.name !== "word/document.xml") return false;
      if (seen || f.originalSize > 2e6 || !f.originalSize)
        throw Error("Invalid DOCX size");
      seen = true;
      return true;
    },
  });
  if (!seen) throw Error("Missing Word document");
  const s = strFromU8(parts["word/document.xml"]);
  if (/<!DOCTYPE|<!ENTITY/i.test(s)) throw Error("Unsupported XML");
  return s;
}
