"""Builds a reference library of about 10,000 font files from the fonts on
this PC, for performance tests. Nothing is downloaded.

Every source font is copied several times. In each copy the last character
of the family names is replaced by a digit or letter, so the copies are separate
families with different file contents, and still valid fonts. The result is
synthetic: it has the size and shape of a large library, not its variety.

    python testdata/make-reference-library.py OUT_DIR SOURCE_DIR... [--copies 8]

38 copies of the 1,300 files here give the 50,000-file stretch library.

Do not publish the output: it contains copies of the source fonts.
"""
import os, struct, sys

# One character per copy: 62 copies at most.
MARKS = '0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'
NAME_IDS = {1, 4, 16, 21}          # family, full name, typographic family, WWS family
EXTS = {'.ttf', '.otf', '.ttc', '.otc'}

def name_tables(data):
    """Offsets of the distinct name tables in a font file or collection."""
    def tables(at):
        if at + 12 > len(data):
            return
        n = struct.unpack_from('>H', data, at + 4)[0]
        for i in range(n):
            rec = at + 12 + i * 16
            if rec + 16 > len(data):
                return
            tag, _, off, length = struct.unpack_from('>4sIII', data, rec)
            if tag == b'name' and off + length <= len(data):
                yield off
    if data[:4] == b'ttcf':
        count = struct.unpack_from('>I', data, 8)[0]
        offs = struct.unpack_from('>%dI' % min(count, 256), data, 12)
    else:
        offs = [0]
    seen = set()
    for o in offs:
        for t in tables(o):
            if t not in seen:
                seen.add(t)
                yield t

def patch(data, digit):
    """Replaces the last character of each family name with `digit`."""
    out = bytearray(data)
    changed = False
    for t in name_tables(data):
        if t + 6 > len(data):
            continue
        _, count, strings = struct.unpack_from('>HHH', data, t)
        for i in range(count):
            rec = t + 6 + i * 12
            if rec + 12 > len(data):
                break
            platform, _, _, name_id, length, off = struct.unpack_from('>6H', data, rec)
            if name_id not in NAME_IDS or length == 0:
                continue
            end = t + strings + off + length
            if end > len(data):
                continue
            if platform in (0, 3) and length >= 2:      # UTF-16BE
                out[end - 2:end] = b'\x00' + digit.encode()
                changed = True
            elif platform == 1:                          # one byte per character
                out[end - 1:end] = digit.encode()
                changed = True
    return bytes(out) if changed else None

def main():
    args = [a for a in sys.argv[1:] if not a.startswith('--')]
    copies = 8
    if '--copies' in sys.argv:
        copies = min(int(sys.argv[sys.argv.index('--copies') + 1]), len(MARKS))
        args = [a for a in args if a != str(copies)]
    out_dir, sources = args[0], args[1:]
    files = []
    for src in sources:
        for root, _, names in os.walk(src):
            for n in names:
                if os.path.splitext(n)[1].lower() in EXTS:
                    files.append(os.path.join(root, n))
    files.sort()
    written = skipped = total = 0
    for c in range(copies):
        folder = os.path.join(out_dir, 'set%d' % c)
        os.makedirs(folder, exist_ok=True)
        for i, path in enumerate(files):
            try:
                data = open(path, 'rb').read()
            except OSError:
                skipped += 1
                continue
            new = patch(data, MARKS[c])
            if new is None:
                skipped += 1
                continue
            name = '%05d_%s' % (i, os.path.basename(path))
            with open(os.path.join(folder, name), 'wb') as f:
                f.write(new)
            written += 1
            total += len(new)
    print('%d files written (%.1f GB), %d skipped' % (written, total / 2**30, skipped))

if __name__ == '__main__':
    main()
