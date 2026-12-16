"""Python 3.9+. Read-only log analysis. Outputs one CSV row per minute."""
from pathlib import Path
from datetime import datetime
import csv, re, os, sys, statistics

def read(path):
    rows={}
    first=None
    last=None
    for line in path.open(encoding="utf8",errors="replace"):
        m=re.search(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)",line)
        if not m: continue
        dt=datetime.fromisoformat(m[1])
        cpu=re.search(r"host: ([\d.]+) fps, .*?, (\d+) draws/frame",line)
        if cpu and int(cpu[2])<=2000: cpu=None
        if first is None:
            if not cpu: continue
            first=dt
        t=int((dt-first).total_seconds())
        if t<0: continue
        if cpu: last=t
        group=rows.setdefault(t//60,[[],[],[],[]])
        if cpu: group[0].append(float(cpu[1]))
        fg=re.search(r"XeSS frame generation: [\d.]+ presents a second, ([\d.]+) pictures shown",line)
        if fg:group[1].append(float(fg[1]))
        if "card memory summary" in line:
            d=dict(re.findall(r"(\w+)=(-?\d+)",line))
            if int(d.get("budget_mb",0)) and "card_mb" in d:
                group[2].append(int(d["card_mb"])-int(d["budget_mb"]))
                if "min_headroom_mb" in d:group[3].append(int(d["min_headroom_mb"]))
    return rows,last

def run(path):
    rows,last=read(path)
    if last is None:
        print("Sem amostras de gameplay",file=sys.stderr)
        return
    w=csv.writer(sys.stdout,lineterminator="\n")
    w.writerow(["minuto","amostras_base","fps_base_mediano","fps_base_min_amostrado","amostras_ate_30","fps_exibido_mediano_xess","maior_excesso_resumos_MiB","folga_min_janelas_MiB","situacao"])
    recovered=False
    for i in range(last//60+1):
        fps,fg,over,room=rows.get(i,[[],[],[],[]])
        if (over and max(over)>0) or (room and min(room)<0):recovered=True
        status="sem amostras"
        if fps:
            status="abaixo da meta" if min(fps)<=30 else "acima da meta"
            if recovered and min(fps)>30 and room and min(room)>=0 and over and max(over)<=0:
                status="recuperacao observada no minuto"
                recovered=False
        w.writerow([i+1,len(fps),round(statistics.median(fps),2) if fps else "",min(fps,default=""),sum(x<=30 for x in fps),round(statistics.median(fg),2) if fg else "",max(0,max(over)) if over else "",min(room,default=""),status])
    print(f"Intervalo amostrado: {last}s. Meta de 2h: 7200s. Amostras periodicas, sem garantia entre leituras.",file=sys.stderr)

if __name__=="__main__":
    path=Path(sys.argv[1]) if len(sys.argv)>1 else max((Path(os.environ['APPDATA'])/'app.sherex.amd/logs/sessoes').glob('*jogo.log'),key=lambda p:p.stat().st_mtime,default=None)
    if path is None:sys.exit("Nenhum log de jogo encontrado")
    run(path)
