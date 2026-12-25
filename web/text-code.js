// How a text file is written: read it as it is, and write it back the same way.

const strict = (name, bytes) => {
  try { return new TextDecoder(name, { fatal: true }).decode(bytes); } catch { return null; }
};

/** The letters beyond ASCII that make sense, less the ones that do not. */
const score = text => {
  const bad = (text.match(/\ufffd/g) || []).length;
  return (text.match(/[^\x00-\x7f]/g) || []).length - 2 * bad;
};

/**
 * Old files rarely say how they are written. What is not UTF-8 is most likely Korean of old
 * (CP949, which browsers call EUC-KR), and otherwise western. A file with a few bad bytes, such as
 * a log that was cut off, stays what it mostly is.
 */
export function readText(buffer) {
  const bytes = new Uint8Array(buffer);
  const starts = (...mark) => mark.every((value, i) => bytes[i] === value);
  let encoding = starts(0xff, 0xfe) ? 'utf-16le' : starts(0xfe, 0xff) ? 'utf-16be' : 'utf-8';
  let text = strict(encoding, bytes), damaged = false;
  if (text === null && encoding !== 'utf-8') {
    text = new TextDecoder(encoding).decode(bytes);
    damaged = true;
  } else if (text === null) {
    // Letters of Korean are two bytes beyond ASCII. Where all stand alone they are accents and curly quotes.
    const alone = !bytes.some((value, i) => value > 0x7f && bytes[i + 1] > 0x7f);
    const western = () => { text = new TextDecoder(encoding = 'windows-1252').decode(bytes); };
    if (alone) western();
    else if ((text = strict('euc-kr', bytes)) !== null) encoding = 'euc-kr';
    else {
      // UTF-8 is hard to match by chance, so it goes first.
      encoding = ['utf-8', 'euc-kr'].find(name => score(text = new TextDecoder(name).decode(bytes)) > 0);
      if (encoding) damaged = true; else western();
    }
  }
  const count = pattern => (text.match(pattern) || []).length;
  const both = count(/\r\n/g), feeds = count(/\n/g) - both, returns = count(/\r/g) - both;
  return {
    text, encoding, damaged,
    bom: starts(0xef, 0xbb, 0xbf),
    newline: both && both >= Math.max(feeds, returns) ? '\r\n' : returns > feeds ? '\r' : '\n',
    binary: text.includes('\0'),
  };
}

/** The bytes to save: always UTF-8, with the line ends and the byte order mark of the file as it was. */
export function writeText(text, { newline = '\n', bom = false } = {}) {
  const lines = text.replace(/\r\n?/g, '\n');
  return new TextEncoder().encode((bom ? '\ufeff' : '') + (newline === '\n' ? lines : lines.replaceAll('\n', newline)));
}
