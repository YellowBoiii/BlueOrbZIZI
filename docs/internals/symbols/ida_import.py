# IDA Python : File > Script file. Importe symbols_named.csv (module 'exe'), base 0x100000.
import csv, idc, ida_kernwin
f = ida_kernwin.ask_file(0, "*.csv", "symbols_named.csv")
n = 0
for r in csv.DictReader(open(f)):
    if r["module"] != "exe": continue
    a = int(r["addr_or_module_offset"], 16)
    nm = "".join(c if c.isalnum() or c in "_:" else "_" for c in r["name"])
    if idc.set_name(a, nm, idc.SN_NOWARN | idc.SN_NOCHECK): n += 1
print("labels:", n)
