# Ghidra (Jython) : Script Manager > run. Importe symbols_named.csv (module 'exe') comme labels.
# Base de l'exe = 0x100000 (code.bin décompressé chargé à 0x100000). ISA thumb: adresse impaire non requise ici.
import csv
from ghidra.program.model.symbol import SourceType
f = askFile("symbols_named.csv", "OK")
n = 0
for r in csv.DictReader(open(f.getAbsolutePath())):
    if r["module"] != "exe": continue
    a = toAddr(int(r["addr_or_module_offset"], 16))
    nm = r["name"].replace(" ", "_").replace("[", "_").replace("]", "")
    try:
        createLabel(a, nm, True, SourceType.IMPORTED); n += 1
    except: pass
print("labels: %d" % n)
