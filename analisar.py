"""Resumo local e offline dos logs Sherex. Python 3.9+."""
import os, re, sys, statistics
from pathlib import Path

def report(path):
    fps, memory, times = [], [], []
    with path.open(encoding="utf-8", errors="replace") as lines:
        for line in lines:
            if "host: " in line:
                m = re.search(r"host: ([\d.]+) fps, [\d.]+ ms/frame .*?, (\d+) draws/frame", line)
                if m and int(m[2]) > 2000:
                    fps.append(float(m[1]))
                    stamp = re.search(r"T(\d\d:\d\d:\d\d)",line)
                    times.append(stamp[1] if stamp else "?")
            if "card memory summary" in line:
                row = {k:int(v) for k,v in re.findall(r"(\w+)=(-?\d+)",line)}
                if row.get("budget_mb",0)>0 and "card_mb" in row:
                    memory.append(row)
    print(path.name, len(fps), "amostras de FPS com >2000 draws/frame")
    n = len(fps)//4
    if n:
        print("  FPS mediano em quatro grupos sucessivos:", " / ".join(
            f"{statistics.median(x):.1f}" for x in (fps[:n],fps[n:2*n],fps[2*n:3*n],fps[3*n:])))
    start = len(fps)
    while start and fps[start-1] < 10:
        start -= 1
    if start < len(fps):
        print("  Amostras finais consecutivas abaixo de 10 FPS no filtro:",len(fps)-start,
              "| UTC",times[start],"a",times[-1])
    if memory:
        diff = [r["card_mb"]-r["budget_mb"] for r in memory]
        last = memory[-1]
        print("  Resumos acima do DXGI:",sum(d>0 for d in diff),"/",len(diff),
              "| excesso maximo entre resumos (MiB):",max(0,max(diff)))
        print("  Ultimo resumo (MiB):",last["card_mb"],"/",last["budget_mb"],
              "| cache de mips:",last.get("kept_mb"),"| realocacoes sem espaco:",last.get("no_room"))
    else:
        print("  Sem resumos de VRAM com orcamento valido.")
if __name__=="__main__":
    logs = [Path(x) for x in sys.argv[1:]] or sorted(
        (Path(os.environ["APPDATA"])/"app.sherex.amd/logs/sessoes").glob("*jogo.log"),
        key=lambda p:p.stat().st_mtime, reverse=True)[:3]
    if not logs:
        print("Nenhum log de jogo encontrado.")
    for path in logs:
        report(path)
