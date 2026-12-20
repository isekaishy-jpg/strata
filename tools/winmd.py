"""Which pointers in Win32's metadata are to an array, read from `Windows.Win32.winmd` (ECMA-335).

windows-sys is made from this file and leaves the marks out: `NativeArrayInfo` on a parameter or a field
that is an array, and `MemorySize` on a buffer whose size in bytes another parameter gives.
"""
import struct
from pathlib import Path

ARRAY, BYTES = "NativeArrayInfoAttribute", "MemorySizeAttribute"

# Each table's columns: a size in bytes, "s" a string, "g" a GUID, "b" a blob, a table's number, or
# the tables one of several may come from.
TYPE_DEF_OR_REF = (2, 1, 27)
HAS_CONSTANT = (4, 8, 23)
HAS_ATTRIBUTE = (6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42, 44, 43)
MEMBER_PARENT = (2, 1, 26, 6, 27)
ATTRIBUTE_TYPE = (None, None, 6, 10, None)
TABLES = {
    0: (2, "s", "g", "g", "g"), 1: ((0, 26, 35, 1), "s", "s"), 2: (4, "s", "s", TYPE_DEF_OR_REF, 4, 6),
    4: (2, "s", "b"), 6: (4, 2, 2, "s", "b", 8), 8: (2, 2, "s"), 9: (2, TYPE_DEF_OR_REF), 10: (MEMBER_PARENT, "s", "b"),
    11: (2, HAS_CONSTANT, "b"), 12: (HAS_ATTRIBUTE, ATTRIBUTE_TYPE, "b"), 13: ((4, 8), "b"), 14: (2, (2, 6, 32), "b"),
    15: (2, 4, 2), 16: (4, 4), 17: ("b",), 18: (2, 20), 20: (2, "s", TYPE_DEF_OR_REF), 21: (2, 23), 23: (2, "s", "b"),
    24: (2, 6, (20, 23)), 25: (2, (6, 10), (6, 10)), 26: ("s",), 27: ("b",), 28: (2, (4, 6), "s", 26), 29: (4, 4),
    32: (4, 2, 2, 2, 2, 4, "b", "s", "s"), 35: (2, 2, 2, 2, 4, "b", "s", "s", "b"), 38: (4, "s", "b"),
    39: (4, 4, "s", "s", (38, 35, 39)), 40: (4, 4, "s", (38, 35, 39)), 41: (2, 2), 42: (2, 2, (2, 6), "s"),
}
# A number in TABLES that is a size and not a table: these columns of these tables.
SIZES = {(0, 0), (2, 0), (4, 0), (6, 0), (6, 1), (6, 2), (8, 0), (8, 1), (11, 0), (14, 0), (15, 0), (15, 1), (16, 0),
         (20, 0), (23, 0), (24, 0), (28, 0), (29, 0), (32, 0), (32, 1), (32, 2), (32, 3), (32, 4), (32, 5), (35, 0),
         (35, 1), (35, 2), (35, 3), (35, 4), (38, 0), (39, 0), (39, 1), (40, 0), (40, 1), (42, 0), (42, 1)}


class Metadata:
    def __init__(self, path):
        data = Path(path).read_bytes()
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        sections, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
        plus = struct.unpack_from("<H", data, pe + 24)[0] == 0x20B
        maps = [struct.unpack_from("<IIII", data, pe + 24 + optional + 40 * i + 8) for i in range(sections)]
        place = lambda rva: next(rva - at + raw for size, at, _, raw in maps if at <= rva < at + size)
        cli = place(struct.unpack_from("<I", data, pe + 24 + (112 if plus else 96) + 8 * 14)[0])
        root = place(struct.unpack_from("<I", data, cli + 8)[0])
        at = root + 16 + struct.unpack_from("<I", data, root + 12)[0]
        streams = {}
        count, at = struct.unpack_from("<H", data, at + 2)[0], at + 4
        for _ in range(count):
            offset, size = struct.unpack_from("<II", data, at)
            end = data.index(b"\0", at + 8)
            streams[data[at + 8:end].decode()] = (root + offset, size)
            at = at + 8 + (end - at - 8) // 4 * 4 + 4
        self.data, self.strings = data, streams["#Strings"][0]
        at = streams["#~"][0]
        heaps, valid = data[at + 6], struct.unpack_from("<Q", data, at + 8)[0]
        at += 24
        self.count = {}
        for t in range(64):
            if valid >> t & 1:
                self.count[t] = struct.unpack_from("<I", data, at)[0]
                at += 4
        self.table = {}
        for t in self.count:
            widths, row = [self.width(c, (t, i) in SIZES, heaps) for i, c in enumerate(TABLES[t])], 0
            starts = []
            for w in widths:
                starts.append((row, w))
                row += w
            self.table[t] = (at, row, starts)
            at += row * self.count[t]

    def width(self, column, size, heaps):
        if size:
            return column
        if isinstance(column, str):
            return 4 if heaps & {"s": 1, "g": 2, "b": 4}[column] else 2
        if isinstance(column, tuple):
            bits = (len(column) - 1).bit_length()
            return 4 if max(self.count.get(t, 0) for t in column if t is not None) >= 1 << (16 - bits) else 2
        return 4 if self.count.get(column, 0) >= 1 << 16 else 2

    def cell(self, table, row, column):
        at, size, starts = self.table[table]
        start, width = starts[column]
        at += size * (row - 1) + start
        return int.from_bytes(self.data[at:at + width], "little")

    def column(self, table, column):
        """Every row's value in one column, the first row's first."""
        at, size, starts = self.table[table]
        start, width = starts[column]
        data = self.data[at:at + size * self.count[table]]
        read = {2: "<H", 4: "<I"}[width]
        return [v for v, in struct.iter_unpack(read, b"".join(data[i:i + width] for i in range(start, len(data), size)))]

    def text(self, table, row, column):
        at = self.strings + self.cell(table, row, column)
        return self.data[at:self.data.index(b"\0", at)].decode("utf8")

    def run(self, table, row, column, into):
        """The rows of `into` that belong to `row`: from its first to the next row's first."""
        first = self.cell(table, row, column)
        last = self.cell(table, row + 1, column) if row < self.count[table] else self.count[into] + 1
        return range(first, last)


def array_pointers(path):
    """`(function, parameter number)` and `(type, field)`, each with its namespace as windows-sys splits
    it (`("Win32", "Storage", "FileSystem")`), for every pointer marked: whether it is to an array, or
    to what another parameter gives the size of in bytes, which of a record is the size of one."""
    m = Metadata(path)
    # The constructors of the marks, as an attribute names them.
    marks = {}
    for row in range(1, m.count[10] + 1):
        parent = m.cell(10, row, 0)
        if parent & 7 == 1 and (name := m.text(1, parent >> 3, 1)) in (ARRAY, BYTES):
            marks[row << 3 | 3] = name == ARRAY
    for row in range(1, m.count[2] + 1):
        if (name := m.text(2, row, 1)) in (ARRAY, BYTES):
            marks.update((method << 3 | 2, name == ARRAY) for method in m.run(2, row, 5, 6))
    marked = {4: {}, 8: {}}
    for owner, constructor in zip(m.column(12, 0), m.column(12, 1)):
        if constructor in marks:
            table = HAS_ATTRIBUTE[owner & 31]
            if table in marked:
                marked[table][owner >> 5] = marks[constructor] or marked[table].get(owner >> 5, False)
    # A type inside another goes by the other's name and its place there: `DEVMODEW_0`.
    names, inside = {}, {}
    for row in range(1, m.count[41] + 1):
        inner, outer = m.cell(41, row, 0), m.cell(41, row, 1)
        inside.setdefault(outer, []).append(inner)
    def call(row, ns, text):
        names[row] = (ns, text)
        for i, inner in enumerate(inside.get(row, ())):
            call(inner, ns, f"{text}_{i}")
    nested = {i for inners in inside.values() for i in inners}
    for row in range(1, m.count[2] + 1):
        if row not in nested:
            call(row, tuple(m.text(2, row, 2).split(".")[1:]), m.text(2, row, 1))
    params, fields = {}, {}
    for row, (ns, owner) in names.items():
        for field in m.run(2, row, 4, 4):
            if field in marked[4]:
                fields[ns, owner, m.text(4, field, 1)] = marked[4][field]
        for method in m.run(2, row, 5, 6):
            called = m.text(6, method, 3)
            # A function of a DLL is in its namespace's `Apis`; a callback is a type with an `Invoke`.
            key = called if owner == "Apis" else owner if called == "Invoke" else None
            for param in m.run(6, method, 5, 8):
                if key and param in marked[8]:
                    params[ns, key, m.cell(8, param, 1) - 1] = marked[8][param]
    return params, fields
