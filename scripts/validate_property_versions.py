"""Check property additions, removals and changed choices across Minecraft versions.

Supply misode/mcmeta blocks/data.json from each <version>-summary tag as
<version>.json in the registry directory. Only generated chunks are edited.
"""

import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from validate_anvil import REGION, parse, records
from validate_inventories import palette_values
from validate_legacy_states import checked
from validate_machines import check_rejected_edit
from validate_materials import make_section, material_region
from validate_scripts import run


# DataVersion and Git blob ID. The fixture derives the test cases directly
# from differences between the two block registries in each pair.
REGISTRIES = {
    "19w35a": (2201, "3c00a96345ea41051a0df40679dd93bbb83cf2d4"),
    "19w36a": (2203, "3a39e59f9b4c785f37f513fb7fc43212aa285b95"),
    "20w12a": (2515, "b5faac2f96e9034c6e4f861e17f4834cf9a1454c"),
    "20w13a": (2520, "2a53239e32677091a596d2ca086f3799391dfd8c"),
    "20w29a": (2571, "a7b0ad51b4cf20f2b0e9e3573cab9ad8241c2410"),
    "20w30a": (2572, "f3d7efd799c66ee2d726277d5b0d6a51e79e62ec"),
    "1.16.2-pre1": (2573, "79dae27be7ee5ac2eb5a3c599fb6808dd92e1728"),
    "21w10a": (2699, "b7927ba57c09e2f21d5f74c3b9f7e7e98db2ae6f"),
    "21w11a": (2703, "c90c9781cb83fe8229bd4f39457d84cfc4fcfdf9"),
    "21w16a": (2711, "51cc0ca240d21688b8960bc9ced9164174ff4ced"),
    "21w17a": (2712, "623cbfe7f0de67da60abd80e55d860427d955f6d"),
    "1.19.4": (3337, "8a441276ceebaead1c6894f99d5442e938304c9c"),
    "23w12a": (3442, "0e0adbebc0a2e6b8e610fd26b42b59eff811b40d"),
    "23w13a": (3443, "d61168895edd614c530e56053cce3c17df6f73f5"),
    "23w33a": (3570, "d58f225b95dad9b767282c6ef729488c68082738"),
    "23w35a": (3571, "17495cfcc148ebe1a64aac03cc997ddf62771448"),
    "1.21.3": (4082, "aea5b44da10f58f171ac18e4ceaf162ae2d6b6a1"),
    "24w44a": (4174, "016e7beff56d67e83a90df15417a60dcbc903ae7"),
    "1.21.4": (4189, "41d3bc6b34a99db5ae7a1f59cd96320ea91cea4a"),
    "25w02a": (4298, "64df54a7ee512f8bd3166bd8db84395c4d5365ea"),
    "26.4-snapshot-3": (5122, "1a32bd7c6027ce03f9716611d50dc040cff1102e"),
    "26.4-snapshot-4": (5124, "cf404be5bc11198cb4a6b317dc6b913cb7816631"),
}
PAIRS = (
    ("19w35a", "19w36a"),
    ("20w12a", "20w13a"),
    ("20w29a", "20w30a"),
    ("20w30a", "1.16.2-pre1"),
    ("21w10a", "21w11a"),
    ("21w16a", "21w17a"),
    ("1.19.4", "23w12a"),
    ("23w12a", "23w13a"),
    ("23w33a", "23w35a"),
    ("1.21.3", "24w44a"),
    ("1.21.4", "25w02a"),
    ("26.4-snapshot-3", "26.4-snapshot-4"),
)


def differences(left, right):
    for block in sorted(left.keys() & right.keys()):
        before, after = left[block][0], right[block][0]
        for field in sorted(before.keys() | after.keys()):
            for value in sorted(set(before.get(field, [])) ^ set(after.get(field, []))):
                yield block, field, value


def verify(case, exe, version, registry, block, field, value):
    fields, defaults = registry[block]
    initial = dict(defaults)
    choices = fields.get(field, [])
    accepted = value in choices
    if accepted:
        # The successful case must change a block, even for the default.
        initial[field] = next(item for item in choices if item != value)
    check_edit(case, exe, version, block, initial, field, value, accepted)
    return accepted


def check_edit(case, exe, version, block, initial, field, value, accepted=True):
    pos = (2, 5, 3)
    original = material_region(version, [(pos, block, initial, 0)])
    source = case / "input" / REGION
    source.parent.mkdir(parents=True)
    source.write_bytes(original)
    rule = f"{block}={{Name:{block},Properties:{{{field}:'{value}'}}}}"
    if not accepted:
        check_rejected_edit(exe, case, original, rule, field)
        # Missing default fields must not let a script mix the two layouts.
        compact = material_region(version, [(pos, block, {}, 0)])
        source.write_bytes(compact)
        check_rejected_edit(exe, case, compact, rule, field)
        return
    run(exe, "-m", "change", "-w", case / "input", "-o", case / "edited",
        "--fields", f'ReplaceBlocks="{rule}"')
    previous, = records(source)
    record, = records(case / "edited" / REGION)
    assert source.read_bytes() == original and previous[:2] == record[:2]
    edited = parse(record[2])
    assert edited["DataVersion"] == version
    section = edited["Level"]["Sections"][0] if version < 2800 else edited["sections"][0]
    expected = make_section(version, 0, {}, [(pos, block, initial | {field: value}, 0)])
    assert (palette_values(section) == palette_values(expected)).all(), (version, rule)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("registries", type=Path)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    data = {tag: json.loads(checked(args.registries / f"{tag}.json", blob))
            for tag, (_, blob) in REGISTRIES.items()}
    changes = values = 0
    with TemporaryDirectory(prefix="mca-properties-") as work:
        for left, right in PAIRS:
            rows = list(differences(data[left], data[right]))
            assert rows, (left, right)
            changes += len({(block, field) for block, field, _ in rows})
            for block, field, value in rows:
                results = []
                for tag in (left, right):
                    case = Path(work) / str(values) / tag
                    results.append(verify(case, exe, REGISTRIES[tag][0], data[tag], block, field, value))
                assert sum(results) == 1, (block, field, value, left, right)
                values += 1
    print(f"Checked {changes} property changes in {len(data)} registries. "
          f"Verified {values} edits and rejected {values} on full and compact states, with and without force.")


if __name__ == "__main__":
    main()
