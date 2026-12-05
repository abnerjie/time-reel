// Time Reel 图标生成器：程序化绘制 256x256 PNG，封装为 icon.ico
// 用法: node scripts/gen_icon.js   （输出到 src-tauri/icons/）
// 设计：Midnight Black 底 + Champagne Gold 胶片框 + 上下齿孔
const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");

const SIZE = 256;
const BG = [11, 14, 20, 255]; // #0B0E14
const GOLD = [212, 175, 122, 255]; // #D4AF7A
const GOLD_DIM = [156, 127, 86, 255];
const BLACK = [2, 3, 4, 255];

const px = new Uint8Array(SIZE * SIZE * 4);

function setPx(x, y, [r, g, b, a]) {
  if (x < 0 || y < 0 || x >= SIZE || y >= SIZE) return;
  const i = (y * SIZE + x) * 4;
  px[i] = r; px[i + 1] = g; px[i + 2] = b; px[i + 3] = a;
}

function fillRect(x0, y0, w, h, c) {
  for (let y = y0; y < y0 + h; y++) for (let x = x0; x < x0 + w; x++) setPx(x, y, c);
}

function fillRoundRect(x0, y0, w, h, r, c) {
  for (let y = y0; y < y0 + h; y++) {
    for (let x = x0; x < x0 + w; x++) {
      const dx = Math.max(x0 - x + r, 0, x - (x0 + w - 1 - r));
      const dy = Math.max(y0 - y + r, 0, y - (y0 + h - 1 - r));
      if (dx * dx + dy * dy <= r * r) setPx(x, y, c);
    }
  }
}

// 底
fillRect(0, 0, SIZE, SIZE, BG);

// 中央胶片框（横向画幅 4:3 比例感）
const fw = 168, fh = 126, fx = (SIZE - fw) / 2, fy = (SIZE - fh) / 2;
// 外框描边
for (let t = 0; t < 6; t++) {
  fillRoundRect(fx - 6 - t, fy - 6 - t, fw + 12 + 2 * t, fh + 12 + 2 * t, 14, t === 0 ? GOLD : BG);
}
// 画幅黑底
fillRoundRect(fx, fy, fw, fh, 8, BLACK);
// 画幅内金色小圆月（记忆的光点）
for (let y = -22; y <= 22; y++) for (let x = -22; x <= 22; x++) {
  if (x * x + y * y <= 22 * 22) setPx(SIZE / 2 + x, SIZE / 2 + y - 8, GOLD);
}
// 底部地平线（山形简化：两条斜线）
for (let i = 0; i < 60; i++) {
  setPx(fx + 28 + i, fy + fh - 26 - i * 0.35, GOLD_DIM);
  setPx(fx + 28 + i, fy + fh - 25 - i * 0.35, GOLD_DIM);
}
for (let i = 0; i < 70; i++) {
  setPx(fx + 88 + i, fy + fh - 47 + i * 0.45, GOLD_DIM);
  setPx(fx + 88 + i, fy + fh - 46 + i * 0.45, GOLD_DIM);
}

// 上下齿孔带
const holeW = 22, holeH = 14, gap = 14;
const totalW = fw + 12;
const n = Math.floor(totalW / (holeW + gap));
const startX = fx - 6 + (totalW - (n * holeW + (n - 1) * gap)) / 2;
for (const bandY of [fy - 44, fy + fh + 30]) {
  for (let i = 0; i < n; i++) {
    fillRoundRect(Math.round(startX + i * (holeW + gap)), bandY, holeW, holeH, 4, GOLD);
  }
}

// ---- PNG 编码（filter 0 每行）----
function crc32(buf) {
  let c, table = crc32.table;
  if (!table) {
    table = crc32.table = new Int32Array(256);
    for (let i = 0; i < 256; i++) {
      c = i;
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      table[i] = c;
    }
  }
  c = -1;
  for (let i = 0; i < buf.length; i++) c = (c >>> 8) ^ table[(c ^ buf[i]) & 255];
  return (c ^ -1) >>> 0;
}

function chunk(type, data) {
  const out = Buffer.alloc(8 + data.length + 4);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, "ascii");
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

const raw = Buffer.alloc(SIZE * (SIZE * 4 + 1));
for (let y = 0; y < SIZE; y++) {
  raw[y * (SIZE * 4 + 1)] = 0; // filter none
  Buffer.from(px.buffer, y * SIZE * 4, SIZE * 4).copy(raw, y * (SIZE * 4 + 1) + 1);
}

const ihdr = Buffer.alloc(13);
ihdr: {
  ihdr.writeUInt32BE(SIZE, 0);
  ihdr.writeUInt32BE(SIZE, 4);
  ihdr[8] = 8;  // bit depth
  ihdr[9] = 6;  // RGBA
  ihdr[10] = 0; ihdr[11] = 0; ihdr[12] = 0;
}

const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);

// ---- ICO 封装（PNG-in-ICO，Vista+）----
const ico = Buffer.alloc(6 + 16);
ico.writeUInt16LE(0, 0); ico.writeUInt16LE(1, 2); ico.writeUInt16LE(1, 4);
ico[6] = 0; ico[7] = 0; // 256x256 → 0
ico[8] = 0; ico[9] = 0;
ico.writeUInt16LE(1, 10); ico.writeUInt16LE(32, 12);
ico.writeUInt32BE(png.length, 14); // bytesInRes（注意：此处字段为 LE）
ico.writeUInt32LE(png.length, 14);
ico.writeUInt32LE(6 + 16, 18);
const icoBuf = Buffer.concat([ico, png]);

const outDir = path.join(__dirname, "..", "src-tauri", "icons");
fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(path.join(outDir, "icon.ico"), icoBuf);
fs.writeFileSync(path.join(outDir, "icon.png"), png);
// Tauri bundle 常用尺寸占位（MVP 只确保 ico 存在；其余 Phase 4 精细化）
fs.writeFileSync(path.join(outDir, "32x32.png"), png);
fs.writeFileSync(path.join(outDir, "128x128.png"), png);
fs.writeFileSync(path.join(outDir, "128x128@2x.png"), png);
console.log("icons written:", outDir, "png", png.length, "bytes");
