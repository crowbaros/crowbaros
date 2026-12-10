#!/usr/bin/env python3
"""Pack a Chromium MV3 extension into a signed CRX3 archive and install its
managed policy and native messaging host manifest into a target root.

Uses only the Python standard library (pure-Python NIST P-256 ECDSA) so Base
image builds require no extra host packages and commit no private keys to git.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import secrets
import struct
import zipfile

_P = 0xFFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF
_A = _P - 3
_B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
_GX = 0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296
_GY = 0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5
_G = (_GX, _GY)

_SPKI_PREFIX = bytes.fromhex(
    "3059301306072a8648ce3d020106082a8648ce3d03010703420004"
)

CRX3_MAGIC = b"Cr24"
CRX3_VERSION = 3
CRX3_SIGNED_DATA_PREFIX = b"CRX3 SignedData\x00"

EXTENSION_SHARE_DIR = "/usr/share/crowbaros/chromium-quote"
NATIVE_HOST_NAME = "com.crowbaros.quote"
NATIVE_HOST_PATH = "/usr/local/lib/crowbaros/crowbar-quote-native-host"
MANAGED_POLICY_RELS = (
    "etc/chromium/policies/managed/crowbaros-quote.json",
    "etc/opt/chrome/policies/managed/crowbaros-quote.json",
)
NATIVE_MANIFEST_RELS = (
    f"etc/chromium/native-messaging-hosts/{NATIVE_HOST_NAME}.json",
    f"etc/opt/chrome/native-messaging-hosts/{NATIVE_HOST_NAME}.json",
)


def _point_add(p1, p2):
    if p1 is None:
        return p2
    if p2 is None:
        return p1
    x1, y1 = p1
    x2, y2 = p2
    if x1 == x2:
        if (y1 + y2) % _P == 0:
            return None
        lam = (3 * x1 * x1 + _A) * pow(2 * y1, -1, _P) % _P
    else:
        lam = (y2 - y1) * pow(x2 - x1, -1, _P) % _P
    x3 = (lam * lam - x1 - x2) % _P
    y3 = (lam * (x1 - x3) - y1) % _P
    return (x3, y3)


def _scalar_mul(k, point):
    result = None
    addend = point
    while k > 0:
        if k & 1:
            result = _point_add(result, addend)
        addend = _point_add(addend, addend)
        k >>= 1
    return result


def _spki_from_private(priv):
    qx, qy = _scalar_mul(priv, _G)
    return _SPKI_PREFIX + qx.to_bytes(32, "big") + qy.to_bytes(32, "big")


def _der_int(value):
    raw = value.to_bytes((value.bit_length() + 7) // 8 or 1, "big")
    if raw[0] & 0x80:
        raw = b"\x00" + raw
    return b"\x02" + bytes([len(raw)]) + raw


def _ecdsa_sign_der(priv, message):
    z = int.from_bytes(hashlib.sha256(message).digest(), "big")
    while True:
        k = secrets.randbelow(_N - 1) + 1
        rx, _ = _scalar_mul(k, _G)
        r = rx % _N
        if r == 0:
            continue
        s = (pow(k, -1, _N) * (z + r * priv)) % _N
        if s == 0:
            continue
        if s > _N // 2:
            s = _N - s
        body = _der_int(r) + _der_int(s)
        return b"\x30" + bytes([len(body)]) + body


def _parse_der_sig(sig):
    if len(sig) < 8 or sig[0] != 0x30 or sig[1] != len(sig) - 2:
        raise ValueError("Invalid DER ECDSA signature sequence")
    idx = 2
    ints = []
    for _ in range(2):
        if idx + 2 > len(sig) or sig[idx] != 0x02:
            raise ValueError("Invalid DER integer tag")
        length = sig[idx + 1]
        idx += 2
        raw = sig[idx:idx + length]
        if len(raw) != length:
            raise ValueError("Truncated DER integer")
        ints.append(int.from_bytes(raw, "big"))
        idx += length
    if idx != len(sig):
        raise ValueError("Trailing bytes in DER ECDSA signature")
    return ints[0], ints[1]


def verify_ecdsa_spki(spki_der, message, sig_der):
    """Verify an ASN.1 DER ECDSA-SHA256 signature against a P-256 SPKI key."""
    if not spki_der.startswith(_SPKI_PREFIX) or len(spki_der) != len(_SPKI_PREFIX) + 64:
        return False
    qx = int.from_bytes(spki_der[len(_SPKI_PREFIX):len(_SPKI_PREFIX) + 32], "big")
    qy = int.from_bytes(spki_der[len(_SPKI_PREFIX) + 32:], "big")
    if (qy * qy - (qx * qx * qx + _A * qx + _B)) % _P != 0:
        return False
    r, s = _parse_der_sig(sig_der)
    if not (1 <= r < _N and 1 <= s < _N):
        return False
    z = int.from_bytes(hashlib.sha256(message).digest(), "big")
    w = pow(s, -1, _N)
    u1 = (z * w) % _N
    u2 = (r * w) % _N
    point = _point_add(_scalar_mul(u1, _G), _scalar_mul(u2, (qx, qy)))
    return point is not None and (point[0] % _N) == r


def _encode_varint(value):
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def _decode_varint(buf, offset):
    value = 0
    shift = 0
    while offset < len(buf):
        byte = buf[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if not (byte & 0x80):
            return value, offset
        shift += 7
    raise ValueError("Truncated protobuf varint")


def _pb_bytes(field_number, payload):
    tag = (field_number << 3) | 2
    return _encode_varint(tag) + _encode_varint(len(payload)) + payload


def _parse_pb_fields(buf):
    fields = []
    offset = 0
    while offset < len(buf):
        tag, offset = _decode_varint(buf, offset)
        wire_type = tag & 0x07
        field_num = tag >> 3
        if wire_type != 2:
            raise ValueError(f"Unexpected protobuf wire type {wire_type}")
        length, offset = _decode_varint(buf, offset)
        end = offset + length
        if end > len(buf):
            raise ValueError("Truncated protobuf length-delimited field")
        fields.append((field_num, buf[offset:end]))
        offset = end
    return fields


def extension_id_from_crx_id(crx_id):
    if len(crx_id) != 16:
        raise ValueError("crx_id must be 16 bytes")
    chars = []
    for byte in crx_id:
        chars.append(chr(ord("a") + (byte >> 4)))
        chars.append(chr(ord("a") + (byte & 0x0F)))
    return "".join(chars)


def build_extension_zip(source_dir):
    source_path = Path(source_dir)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for file_path in sorted(p for p in source_path.rglob("*") if p.is_file()):
            rel = file_path.relative_to(source_path).as_posix()
            info = zipfile.ZipInfo(rel, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            zf.writestr(info, file_path.read_bytes())
    return buf.getvalue()


def pack_crx3(source_dir, private_key=None):
    """Pack `source_dir` into a signed CRX3 archive.

    Returns `(crx_bytes, extension_id, version)`.
    """
    source_path = Path(source_dir)
    manifest = json.loads((source_path / "manifest.json").read_text(encoding="utf-8"))
    version = manifest["version"]
    zip_bytes = build_extension_zip(source_path)

    priv = private_key if private_key is not None else (secrets.randbelow(_N - 1) + 1)
    spki_der = _spki_from_private(priv)
    crx_id = hashlib.sha256(spki_der).digest()[:16]
    ext_id = extension_id_from_crx_id(crx_id)

    signed_header_data = _pb_bytes(1, crx_id)
    signed_payload = (
        CRX3_SIGNED_DATA_PREFIX
        + struct.pack("<I", len(signed_header_data))
        + signed_header_data
        + zip_bytes
    )
    signature = _ecdsa_sign_der(priv, signed_payload)

    proof = _pb_bytes(1, spki_der) + _pb_bytes(2, signature)
    header = _pb_bytes(3, proof) + _pb_bytes(10000, signed_header_data)
    crx_bytes = CRX3_MAGIC + struct.pack("<II", CRX3_VERSION, len(header)) + header + zip_bytes
    return crx_bytes, ext_id, version


def verify_crx3(crx_bytes):
    """Verify a CRX3 archive's framing, protobuf header, ECDSA signature, and ZIP."""
    if len(crx_bytes) < 12 or crx_bytes[:4] != CRX3_MAGIC:
        raise ValueError("Missing Cr24 magic")
    version, header_len = struct.unpack("<II", crx_bytes[4:12])
    if version != CRX3_VERSION:
        raise ValueError(f"Unsupported CRX version {version}")
    header_bytes = crx_bytes[12:12 + header_len]
    zip_bytes = crx_bytes[12 + header_len:]
    if len(header_bytes) != header_len:
        raise ValueError("Truncated CRX3 header")

    fields = _parse_pb_fields(header_bytes)
    signed_header_data = None
    proofs = []
    for num, val in fields:
        if num == 10000:
            signed_header_data = val
        elif num == 3:
            proofs.append(val)
    if signed_header_data is None or not proofs:
        raise ValueError("Missing signed_header_data or ECDSA proof")

    sd_fields = dict(_parse_pb_fields(signed_header_data))
    crx_id = sd_fields.get(1)
    if crx_id is None or len(crx_id) != 16:
        raise ValueError("Missing 16-byte crx_id in SignedData")

    signed_payload = (
        CRX3_SIGNED_DATA_PREFIX
        + struct.pack("<I", len(signed_header_data))
        + signed_header_data
        + zip_bytes
    )

    verified = False
    for proof in proofs:
        pf = dict(_parse_pb_fields(proof))
        pub = pf.get(1)
        sig = pf.get(2)
        if pub and sig and hashlib.sha256(pub).digest()[:16] == crx_id:
            if verify_ecdsa_spki(pub, signed_payload, sig):
                verified = True
                break
    if not verified:
        raise ValueError("CRX3 ECDSA signature verification failed")

    with zipfile.ZipFile(io.BytesIO(zip_bytes), "r") as zf:
        if zf.testzip() is not None:
            raise ValueError("Corrupt ZIP payload inside CRX3")
        names = set(zf.namelist())
        if "manifest.json" not in names:
            raise ValueError("CRX3 ZIP payload missing manifest.json")
    return extension_id_from_crx_id(crx_id), names


def install_into_root(source_dir, root_dir, private_key=None):
    """Pack and install extension.crx, update.xml, managed policy, and native
    messaging host manifest under `root_dir`."""
    root = Path(root_dir)
    crx_bytes, ext_id, version = pack_crx3(source_dir, private_key=private_key)
    verify_crx3(crx_bytes)

    share_dir = root / EXTENSION_SHARE_DIR.lstrip("/")
    share_dir.mkdir(parents=True, exist_ok=True)
    crx_path = share_dir / "extension.crx"
    crx_path.write_bytes(crx_bytes)
    crx_path.chmod(0o644)

    update_xml = (
        "<?xml version='1.0' encoding='UTF-8'?>\n"
        "<gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'>\n"
        f"  <app appid='{ext_id}'>\n"
        f"    <updatecheck codebase='file://{EXTENSION_SHARE_DIR}/extension.crx' version='{version}' />\n"
        "  </app>\n"
        "</gupdate>\n"
    )
    update_path = share_dir / "update.xml"
    update_path.write_text(update_xml, encoding="utf-8")
    update_path.chmod(0o644)

    policy = {
        "ExtensionInstallForcelist": [
            f"{ext_id};file://{EXTENSION_SHARE_DIR}/update.xml",
        ],
        "NativeMessagingAllowlist": [NATIVE_HOST_NAME],
    }
    policy_text = json.dumps(policy, indent=2) + "\n"
    for rel in MANAGED_POLICY_RELS:
        policy_path = root / rel
        policy_path.parent.mkdir(parents=True, exist_ok=True)
        policy_path.write_text(policy_text, encoding="utf-8")
        policy_path.chmod(0o644)

    native_manifest = {
        "name": NATIVE_HOST_NAME,
        "description": "CrowbarOS shell quote intake bridge",
        "path": NATIVE_HOST_PATH,
        "type": "stdio",
        "allowed_origins": [f"chrome-extension://{ext_id}/"],
    }
    native_text = json.dumps(native_manifest, indent=2) + "\n"
    for rel in NATIVE_MANIFEST_RELS:
        native_path = root / rel
        native_path.parent.mkdir(parents=True, exist_ok=True)
        native_path.write_text(native_text, encoding="utf-8")
        native_path.chmod(0o644)
    return ext_id, version


def main():
    parser = argparse.ArgumentParser(description="Pack and install the CrowbarOS Chromium Quote extension.")
    parser.add_argument("--source", required=True, help="Directory containing manifest.json and extension files")
    parser.add_argument("--root", required=True, help="Target rootfs staging directory")
    args = parser.parse_args()
    install_into_root(args.source, args.root)


if __name__ == "__main__":
    main()
