"""Writes deterministic pages with crop offsets, quarter turns and mixed sizes.

Run as: python make_geometry_fixture.py geometry.pdf
"""

import sys

MARKER = (100.0, 150.0, 180.0, 210.0)
PAGES = [
    ([0, 0, 612, 792], [50, 60, 562, 732], 0),
    ([0, 0, 612, 792], [50, 60, 562, 732], 90),
    ([0, 0, 612, 792], [50, 60, 562, 732], 180),
    ([0, 0, 612, 792], [50, 60, 562, 732], 270),
    ([0, 0, 792, 612], [30, 40, 762, 572], 0),
]


def number(value):
    return str(int(value)) if float(value).is_integer() else str(value)


objects = {}
page_numbers = []
next_number = 3
for media, crop, rotation in PAGES:
    page = next_number
    content = next_number + 1
    next_number += 2
    page_numbers.append(page)
    left, bottom, right, top = MARKER
    stream = (
        f"q 0.2 0.4 0.8 rg {number(left)} {number(bottom)} "
        f"{number(right - left)} {number(top - bottom)} re f Q\n"
    ).encode("ascii")
    objects[content] = b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"endstream"
    objects[page] = (
        f"<< /Type /Page /Parent 2 0 R /MediaBox [{' '.join(map(number, media))}] "
        f"/CropBox [{' '.join(map(number, crop))}] /Rotate {rotation} "
        f"/UserUnit 1 /Contents {content} 0 R /Resources << >> >>"
    ).encode("ascii")

objects[1] = b"<< /Type /Catalog /Pages 2 0 R >>"
objects[2] = (
    f"<< /Type /Pages /Kids [{' '.join(f'{page} 0 R' for page in page_numbers)}] "
    f"/Count {len(page_numbers)} >>"
).encode("ascii")

out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
offsets = {}
for number, body in sorted(objects.items()):
    offsets[number] = len(out)
    out += f"{number} 0 obj\n".encode("ascii") + body + b"\nendobj\n"
xref = len(out)
out += f"xref\n0 {len(objects) + 1}\n".encode("ascii")
out += b"0000000000 65535 f \n"
for number in sorted(objects):
    out += f"{offsets[number]:010d} 00000 n \n".encode("ascii")
out += (
    f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\n"
    f"startxref\n{xref}\n%%EOF\n"
).encode("ascii")
open(sys.argv[1], "wb").write(out)
