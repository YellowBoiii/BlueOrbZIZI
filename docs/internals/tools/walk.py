import socket,sys
port=int(sys.argv[1]); s=socket.create_connection(("127.0.0.1",port),timeout=300); f=s.makefile("rw")
def c(x): f.write(x+"\n"); f.flush(); return f.readline().strip()
# args: sequences like DOWN:90 LEFT:30 A:4 W:60
for a in sys.argv[2:]:
    k,n=a.split(":")
    if k=="W": c(f"wait {n}")
    else: c(f"press {k} {n}")
print(c("shot C:/Users/drifi/AppData/Local/Temp/claude/s/744297397733/scratchpad/docs_run/w%d.png"%port)); print(c("status")[:140])
