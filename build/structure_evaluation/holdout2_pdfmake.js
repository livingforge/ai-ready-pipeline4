// Sets the documents gen_holdout2_pdf.py describes with pdfmake.
//
//     node holdout2_pdfmake.js JOBS.json
//
// JOBS.json is [{out, fonts, dd}]. A table of `dd` may carry `rule`:
// {h: [{w, c, d}], v: [{w, c, d}], pad: [x, y]}, the width, colour and dash
// of each of its horizontal and vertical lines; `dd.furniture` is
// {header, number} with {n} and {N} for the page and the pages.
const fs = require('fs');
const PdfPrinter = require('pdfmake');

function layouts(node) {
  if (Array.isArray(node)) { node.forEach(layouts); return; }
  if (!node || typeof node !== 'object') return;
  if (node.table && node.rule) {
    const r = node.rule;
    const at = (list, i) => list[Math.min(i, list.length - 1)];
    node.layout = {
      hLineWidth: i => at(r.h, i).w,
      vLineWidth: i => at(r.v, i).w,
      hLineColor: i => at(r.h, i).c,
      vLineColor: i => at(r.v, i).c,
      hLineStyle: i => (at(r.h, i).d ? { dash: { length: at(r.h, i).d[0], space: at(r.h, i).d[1] } } : null),
      vLineStyle: i => (at(r.v, i).d ? { dash: { length: at(r.v, i).d[0], space: at(r.v, i).d[1] } } : null),
      paddingLeft: () => r.pad[0], paddingRight: () => r.pad[0], paddingTop: () => r.pad[1], paddingBottom: () => r.pad[1],
    };
    delete node.rule;
  }
  Object.values(node).forEach(layouts);
}

for (const job of JSON.parse(fs.readFileSync(process.argv[2], 'utf8'))) {
  const dd = job.dd;
  layouts(dd.content);
  if (dd.furniture) {
    const f = dd.furniture;
    const m = dd.pageMargins;
    if (f.header) dd.header = () => ({ text: f.header, alignment: f.headerAlign, fontSize: 8, margin: [m[0], m[1] - 24, m[2], 0] });
    dd.footer = (n, N) => ({ text: f.number.replace('{n}', n).replace('{N}', N), alignment: f.numberAlign, fontSize: 8, margin: [m[0], 14, m[2], 0] });
    delete dd.furniture;
  }
  const doc = new PdfPrinter(job.fonts).createPdfKitDocument(dd);
  doc.pipe(fs.createWriteStream(job.out));
  doc.end();
}
