#!/usr/bin/env python3
"""Packs PS5Upload as an NSP for the Switch's HOME Menu, with your own console's keys.

    python make_nsp.py                 looks for prod.keys here and in the usual places
    python make_nsp.py C:\\my\\prod.keys

Needs Python 3.8 or newer and nothing else. Two keys are read from the file (header_key and
key_area_key_application_00). They are used on this computer only: this script opens no network
connection and never prints or writes them. The NSP has no Nintendo signature, so the Switch needs
signature patches to install and start it.
"""
import hashlib, multiprocessing, os, re, struct, sys

HERE = os.path.dirname(os.path.abspath(__file__))
TITLE = 0x0500505355500000  # also in title.json
VERSION = 0

# A throwaway RSA key made for this project, not a secret of anyone's. The system checks an NCA's
# second signature against the key inside the program's own permission file, so it goes there too.
RSA_N = int(
    "e3732734aab6c5572d05c8bf2fee63bc8045c4663af97bd3887c50979f8e37d9af45ab6b9cc0bfd6b6119cc984f017a6"
    "09ce76b316ca193f7d48427d46bd387e79f30a468711228bcfc22baf724ce436f18e4f0bffb109091156858b14308e6a"
    "8ed2019855cf8e58bd66a232f2b03b21a41ad869146cdcce06362225e9c47f9b5939821a25283810ba8ddc2bbb9a82cb"
    "7249e418b194e958ea34aec6f8ac332f17e07f6ae5f3d8845ccf3b64d35ebedcb4b9233bea3d83efff13ad2c5308a3b5"
    "5be449108ff9e2d8c87143a5b845abe4f7549215f44df52f739270f510c9e6061f3131c753cbc30548299b9ef8039465"
    "0b82012735a72bc107e0865ded02e6d3", 16)
RSA_D = int(
    "10d0bf74c6d6e55c63bbe4e806eb4e72035fba673e73ef0cd2af3226cb893050312e403ff54cfb6c81cb128c2ed3b099"
    "3a14b55f8479f8dce1ee6e2ff9d8b26d08a75dba9cc60e5cf21aae5a75b901399dfe81e73c0642c9e9ff660c6eb7da47"
    "9425d5855acebca78b3523c7b57bd99b4bee74d26bf6a7bfb98e2b54773b1648950cc7da6d3c265c2d645ddc19150dee"
    "71efa1313edabb626ac2207b84c5e7907bbab81c9cf456046a07f1f768baf36d4ba00d1ab0d911b91fab6fc7d941da3b"
    "e1e30490df8da229720f05db9a44e2b782a0f9ebc178b5ed4145831e8853289a009811331d7b50e387c108bb14b7d2a4"
    "53b25b693140d443c5ec99e895e49bf1", 16)

# ---- AES-128, as the standard library has none

def _tables():
    sbox, p, q = [0] * 256, 1, 1
    while True:
        p ^= (p << 1) ^ (0x11B if p & 0x80 else 0)
        p &= 0xFF
        q ^= q << 1
        q ^= q << 2
        q ^= q << 4
        q &= 0xFF
        if q & 0x80:
            q ^= 0x09
        x = q ^ (q << 1 | q >> 7) ^ (q << 2 | q >> 6) ^ (q << 3 | q >> 5) ^ (q << 4 | q >> 4)
        sbox[p] = (x ^ 0x63) & 0xFF
        if p == 1:
            break
    sbox[0] = 0x63
    t0 = []
    for s in sbox:
        d = (s << 1) ^ (0x11B if s & 0x80 else 0)
        t0.append(d << 24 | s << 16 | s << 8 | (d ^ s))
    ror = lambda t, n: [(v >> n | v << (32 - n)) & 0xFFFFFFFF for v in t]
    return sbox, t0, ror(t0, 8), ror(t0, 16), ror(t0, 24)

S, T0, T1, T2, T3 = _tables()

def expand(key):
    w = list(struct.unpack(">4I", key))
    r = 1
    for i in range(4, 44):
        t = w[i - 1]
        if i % 4 == 0:
            t = (t << 8 | t >> 24) & 0xFFFFFFFF
            t = S[t >> 24] << 24 | S[t >> 16 & 255] << 16 | S[t >> 8 & 255] << 8 | S[t & 255]
            t ^= r << 24
            r = r << 1 ^ (0x11B if r & 0x80 else 0)
        w.append(w[i - 4] ^ t)
    return w

def block(w, a, b, c, d):
    a ^= w[0]; b ^= w[1]; c ^= w[2]; d ^= w[3]
    for i in range(4, 40, 4):
        a, b, c, d = (
            T0[a >> 24] ^ T1[b >> 16 & 255] ^ T2[c >> 8 & 255] ^ T3[d & 255] ^ w[i],
            T0[b >> 24] ^ T1[c >> 16 & 255] ^ T2[d >> 8 & 255] ^ T3[a & 255] ^ w[i + 1],
            T0[c >> 24] ^ T1[d >> 16 & 255] ^ T2[a >> 8 & 255] ^ T3[b & 255] ^ w[i + 2],
            T0[d >> 24] ^ T1[a >> 16 & 255] ^ T2[b >> 8 & 255] ^ T3[c & 255] ^ w[i + 3])
    return (
        (S[a >> 24] << 24 | S[b >> 16 & 255] << 16 | S[c >> 8 & 255] << 8 | S[d & 255]) ^ w[40],
        (S[b >> 24] << 24 | S[c >> 16 & 255] << 16 | S[d >> 8 & 255] << 8 | S[a & 255]) ^ w[41],
        (S[c >> 24] << 24 | S[d >> 16 & 255] << 16 | S[a >> 8 & 255] << 8 | S[b & 255]) ^ w[42],
        (S[d >> 24] << 24 | S[a >> 16 & 255] << 16 | S[b >> 8 & 255] << 8 | S[c & 255]) ^ w[43])

def ecb(w, data):
    return b"".join(struct.pack(">4I", *block(w, *struct.unpack(">4I", data[i:i + 16]))) for i in range(0, len(data), 16))

def xor(a, b):
    return (int.from_bytes(a, "big") ^ int.from_bytes(b, "big")).to_bytes(len(a), "big")

def _ctr(job):
    key, hi, first, data = job
    w = expand(key)
    stream = b"".join(struct.pack(">4I", *block(w, hi >> 32, hi & 0xFFFFFFFF, n >> 32, n & 0xFFFFFFFF))
                      for n in range(first, first + (len(data) + 15) // 16))
    return xor(data, stream[:len(data)])

def ctr(pool, key, hi, offset, data):
    step = 1 << 18
    return b"".join(pool.imap(_ctr, [(key, hi, (offset + i) >> 4, data[i:i + step]) for i in range(0, len(data), step)]))

def xts(key, data):
    """Nintendo's form: sectors of 0x200, their numbers big-endian."""
    k1, k2, out = expand(key[:16]), expand(key[16:]), []
    for s in range(len(data) // 0x200):
        t = int.from_bytes(ecb(k2, s.to_bytes(16, "big")), "little")
        for i in range(s * 0x200, (s + 1) * 0x200, 16):
            m = t.to_bytes(16, "little")
            out.append(xor(ecb(k1, xor(data[i:i + 16], m)), m))
            t = t << 1 ^ (0x87 if t >> 127 else 0)
            t &= (1 << 128) - 1
    return b"".join(out)

# ---- containers

sha = lambda b: hashlib.sha256(b).digest()

def pad(b, to):
    return b + bytes(-len(b) % to)

def pfs0(files, align=0x10):
    names, table, off = b"", b"", 0
    for name, data in files:
        table += struct.pack("<QQII", off, len(data), len(names), 0)
        names += name.encode() + b"\0"
        off += len(data)
    names += bytes(-(0x10 + len(table) + len(names)) % align)
    return struct.pack("<4sIII", b"PFS0", len(files), len(names), 0) + table + names + b"".join(d for _, d in files)

def fs_header(kind, hashing, info):
    # version 2, encryption 3 = AES-CTR; its counter starts from zero.
    return struct.pack("<HBBB3x", 2, kind, hashing, 3) + info.ljust(0xF8, b"\0") + bytes(0x100)

def partition(files, size):
    """A PFS0 with a table of hashes in front: (section, its header)."""
    data = pfs0(files)
    table = b"".join(sha(data[i:i + size]) for i in range(0, len(data), size))
    head = pad(table, 0x200)
    info = sha(table) + struct.pack("<IIQQQQ", size, 2, 0, len(table), len(head), len(data))
    return head + data, fs_header(1, 2, info)

def romfs(data):
    """A RomFS under five levels of hashes."""
    size, levels = 0x4000, [data]
    for _ in range(5):
        below = pad(levels[0], size)
        levels.insert(0, b"".join(sha(below[i:i + size]) for i in range(0, len(below), size)))
    info, body = struct.pack("<4sIII", b"IVFC", 0x20000, 0x20, 7), b""
    for l in levels:
        info += struct.pack("<QQII", len(body), len(l), 14, 0)
        body += pad(l, size)
    return body, fs_header(0, 3, info + bytes(0x20) + sha(pad(levels[0], size)))

def pss(message):
    salt = os.urandom(32)
    h = sha(bytes(8) + sha(message) + salt)
    db = bytes(0x100 - 32 - 32 - 2) + b"\1" + salt
    mask = b"".join(sha(h + struct.pack(">I", i)) for i in range(7))[:len(db)]
    m = bytearray(xor(db, mask) + h + b"\xbc")
    m[0] &= 0x7F
    return pow(int.from_bytes(m, "big"), RSA_D, RSA_N).to_bytes(0x100, "big")

def nca(pool, keys, kind, sections):
    key = os.urandom(16)  # of this file's contents; goes in, itself encrypted
    body, entries, hashes, headers = b"", b"", b"", b""
    for data, header in sections:
        start = 0xC00 + len(body)
        data = pad(data, 0x200)
        body += ctr(pool, key, 0, start, data)
        entries += struct.pack("<IIII", start // 0x200, (start + len(data)) // 0x200, 1, 0)
        hashes += sha(header)
        headers += header
    area = bytes(32) + key + bytes(16)
    main = struct.pack("<4sBBBBQQII", b"NCA3", 0, kind, 0, 0, 0xC00 + len(body), TITLE, 0, 0x000C1100)
    main += bytes(0x20)  # first key generation, no ticket
    main += entries.ljust(0x40, b"\0") + hashes.ljust(0x80, b"\0") + ecb(expand(keys["key_area_key_application_00"]), area)
    main = main.ljust(0x200, b"\0")
    head = bytes(0x100) + (pss(main) if kind == 0 else bytes(0x100)) + main + headers.ljust(0x800, b"\0")
    return xts(keys["header_key"], head) + body

def cnmt(contents):
    out = struct.pack("<QIBBHHHB3xI4x", TITLE, VERSION, 0x80, 0, 0x10, len(contents), 0, 0, 0)
    out += struct.pack("<QII", TITLE + 0x800, 0, 0)
    for data, kind in contents:
        out += sha(data) + sha(data)[:16] + len(data).to_bytes(6, "little") + bytes([kind, 0])
    return out + bytes(0x20)

def npdm(data):
    """Puts our RSA key where the program's permissions name the one to check with."""
    acid = struct.unpack_from("<I", data, 0x78)[0]
    if data[:4] != b"META" or data[acid + 0x200:acid + 0x204] != b"ACID":
        sys.exit("main.npdm is damaged.")
    return data[:acid + 0x100] + RSA_N.to_bytes(0x100, "big") + data[acid + 0x200:]

def read_keys(args):
    home = os.path.expanduser("~")
    places = args or [os.path.join(d, "prod.keys") for d in (os.getcwd(), HERE, os.path.join(home, ".switch"))]
    path = next((p for p in places if os.path.isfile(p)), None)
    if not path:
        sys.exit("No prod.keys found. Dump it from your own Switch (Lockpick_RCM writes it to /switch on the SD card),\n"
                 "then run: python make_nsp.py <path to prod.keys>\nLooked for: " + ", ".join(places))
    found = {}
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            m = re.match(r"\s*(\w+)\s*=\s*([0-9a-fA-F]+)\s*$", line)
            if m and m[1].lower() in ("header_key", "key_area_key_application_00"):
                found[m[1].lower()] = bytes.fromhex(m[2]) if len(m[2]) % 2 == 0 else b""
    for name, n in (("header_key", 32), ("key_area_key_application_00", 16)):
        if len(found.get(name, b"")) != n:
            sys.exit(f"{path} has no usable {name}. Dump the keys again with a current Lockpick_RCM.")
    return found

def main():
    args = sys.argv[1:]
    if args and args[0] in ("-h", "--help"):
        return print(__doc__)
    # A mistake in the cipher would only show on the Switch: check it against the standard's example.
    if ecb(expand(bytes(range(16))), bytes.fromhex("00112233445566778899aabbccddeeff")).hex() != "69c4e0d86a7b0430d8cdb78070b4c55a":
        sys.exit("The AES self-test failed.")
    keys = read_keys(args)
    part = lambda n: open(os.path.join(HERE, n), "rb").read()
    print("Packing. This takes up to a minute.")
    with multiprocessing.Pool() as pool:
        program = nca(pool, keys, 0, [
            partition([("main", part("main")), ("main.npdm", npdm(part("main.npdm")))], 0x10000),
            romfs(part("romfs.bin"))])
        control = nca(pool, keys, 2, [romfs(small_romfs([("control.nacp", part("control.nacp")), ("icon_AmericanEnglish.dat", part("icon.jpg"))]))])
        meta = nca(pool, keys, 1, [partition([(f"Application_{TITLE:016x}.cnmt", cnmt([(program, 1), (control, 3)]))], 0x1000)])
    name = lambda d, end: sha(d)[:16].hex() + end
    out = os.path.join(os.getcwd(), "PS5Upload.nsp")
    with open(out, "wb") as f:
        f.write(pfs0([(name(program, ".nca"), program), (name(control, ".nca"), control), (name(meta, ".cnmt.nca"), meta)], 0x20))
    print(f"Done: {out}")

def small_romfs(files):
    """A RomFS with files in its root only."""
    none = 0xFFFFFFFF
    h = lambda parent, name: _hash(parent, name)
    dirs = struct.pack("<IIIIII", 0, none, none, 0 if files else none, none, 0)
    count = 3
    buckets, table, data, offs = [none] * count, b"", b"", []
    for name, _ in files:
        offs.append(sum(0x20 + (len(n.encode()) + 3 & ~3) for n, _ in files[:len(offs)]))
    for i, (name, body) in enumerate(files):
        n, b = name.encode(), h(0, name.encode()) % count
        data = pad(data, 0x10)
        table += struct.pack("<IIQQII", 0, offs[i + 1] if i + 1 < len(files) else none, len(data), len(body), buckets[b], len(n)) + pad(n, 4)
        buckets[b] = offs[i]
        data += body
    dir_hash = struct.pack("<3I", *[0 if i == h(0, b"") % 3 else none for i in range(3)])
    file_hash = struct.pack(f"<{count}I", *buckets)
    body = pad(bytes(0x50) + bytes(0x1B0) + data, 4)
    at = [len(body)]
    for t in (dir_hash, dirs, file_hash):
        at.append(at[-1] + len(t))
    head = struct.pack("<10Q", 0x50, at[0], len(dir_hash), at[1], len(dirs), at[2], len(file_hash), at[3], len(table), 0x200)
    return head + body[0x50:] + dir_hash + dirs + file_hash + table

def _hash(parent, name):
    h = parent ^ 123456789
    for c in name:
        h = (h >> 5 | h << 27) & 0xFFFFFFFF
        h ^= c
    return h

if __name__ == "__main__":
    main()
