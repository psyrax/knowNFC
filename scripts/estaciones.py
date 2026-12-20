#!/usr/bin/env python3
"""Convert Metrodroid's FeliCa station database to the table knowNFC reads.

    python3 scripts/estaciones.py felica_stations.db3 [stations.tsv]

The database (GPL-3.0) is not part of this repository. Get `felica_stations.db3` from the
Metrodroid project and pass its path. Without a second argument the table is written to the
application's data folder, where Pulso looks for it.
"""
import os
import sqlite3
import sys
from pathlib import Path

COLUMNS = ("AreaCode, LineCode, StationCode, CompanyName, CompanyName_en, LineName, LineName_en,"
           " StationName, StationName_en, Latitude, Longitude")


def default_target() -> Path:
    data = os.environ.get("XDG_DATA_HOME")
    base = Path(data) if data and os.path.isabs(data) else Path.home() / ".local/share"
    return base / "knownfc" / "stations.tsv"


def clean(value) -> str:
    return " ".join(str(value if value is not None else "").split())


def main() -> int:
    if len(sys.argv) not in (2, 3):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    source = Path(sys.argv[1])
    target = Path(sys.argv[2]) if len(sys.argv) == 3 else default_target()
    if not source.is_file():
        print(f"No existe {source}. Descarga felica_stations.db3 de Metrodroid e indica su ruta.", file=sys.stderr)
        return 1
    try:
        rows = sqlite3.connect(f"file:{source}?mode=ro", uri=True).execute(f"SELECT {COLUMNS} FROM StationCode").fetchall()
    except sqlite3.Error as error:
        print(f"{source} no es la base de estaciones de Metrodroid: {error}", file=sys.stderr)
        return 1
    lines = []
    for row in rows:
        try:
            codes = [int(str(code)) for code in row[:3]]
        except ValueError:
            continue
        if not all(0 <= code <= 255 for code in codes):
            continue
        position = [repr(float(v)) if isinstance(v, (int, float)) else "" for v in row[9:11]]
        lines.append("\t".join([*map(str, codes), *map(clean, row[3:9]), *position]))
    if not lines:
        print(f"{source} no trae estaciones; no se escribió nada.", file=sys.stderr)
        return 1
    target.parent.mkdir(parents=True, exist_ok=True)
    temporary = target.with_suffix(".tsv.tmp")
    temporary.write_text("\n".join(sorted(set(lines))) + "\n", encoding="utf-8")
    temporary.replace(target)
    print(f"{len(set(lines))} estaciones en {target}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
