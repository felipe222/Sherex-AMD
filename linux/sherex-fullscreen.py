#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# ---------------------------------------------------------------------------
# sherex-fullscreen.py - coloca a janela do Sherex em tela cheia de verdade.
#
# O motor (vodka.exe) abre uma janela "borderless" dimensionada pela AREA DE
# TRABALHO do Windows/Wine. No GNOME, a area de trabalho exclui o painel
# (aqui o Dash to Panel, 41 px embaixo). Resultado: o 16:9 e encaixado em
# 1920x1039 -> 1847x1039, centralizado, sobrando borda nas laterais e a faixa
# do painel embaixo.
#
# Pedir _NET_WM_STATE_FULLSCREEN (tela cheia de verdade, via EWMH) faz o GNOME
# usar o monitor inteiro (1920x1080) e esconder o painel. Este auxiliar acha a
# janela do jogo no XWayland e pede tela cheia; se a janela for recriada
# (troca de opcao no F10, upscaler etc.) ele pede de novo.
#
# Chamado automaticamente pelo sherex-linux.sh. Para desligar:
#   SHEREX_FULLSCREEN=0 ./sherex-linux.sh
#
# Uso: sherex-fullscreen.py --parent <pid_do_umu> [--class vodka|scarlett]
#                           [--display :0] [--interval 1.0] [--quiet]
# Sai sozinho quando o processo indicado em --parent termina.
# ---------------------------------------------------------------------------
import argparse
import ctypes as C
import ctypes.util
import os
import sys
import time


def load_x11():
    lib = ctypes.util.find_library("X11") or "libX11.so.6"
    X = C.CDLL(lib)
    P, U, I, UI = C.c_void_p, C.c_ulong, C.c_int, C.c_uint
    X.XOpenDisplay.restype = P
    X.XOpenDisplay.argtypes = [C.c_char_p]
    X.XDefaultRootWindow.restype = U
    X.XDefaultRootWindow.argtypes = [P]
    X.XInternAtom.restype = U
    X.XInternAtom.argtypes = [P, C.c_char_p, I]
    X.XGetWindowProperty.restype = I
    X.XGetWindowProperty.argtypes = [
        P, U, U, C.c_long, C.c_long, I, U,
        C.POINTER(U), C.POINTER(I), C.POINTER(C.c_ulong),
        C.POINTER(C.c_ulong), C.POINTER(C.POINTER(C.c_ubyte)),
    ]
    X.XFree.restype = I
    X.XFree.argtypes = [P]
    X.XSendEvent.restype = I
    X.XSendEvent.argtypes = [P, U, I, C.c_long, P]
    X.XFlush.restype = I
    X.XFlush.argtypes = [P]
    X.XCloseDisplay.restype = I
    X.XCloseDisplay.argtypes = [P]
    return X


class _ClientMessage(C.Structure):
    _fields_ = [
        ("type", C.c_int),
        ("serial", C.c_ulong),
        ("send_event", C.c_int),
        ("display", C.c_void_p),
        ("window", C.c_ulong),
        ("message_type", C.c_ulong),
        ("format", C.c_int),
        ("data", C.c_long * 5),
    ]


class _XEvent(C.Union):
    _fields_ = [("xclient", _ClientMessage), ("pad", C.c_long * 24)]


class Fullscreen:
    def __init__(self, display):
        self.X = load_x11()
        name = (display or os.environ.get("DISPLAY") or ":0").encode()
        self.d = self.X.XOpenDisplay(name)
        if not self.d:
            raise RuntimeError("nao consegui abrir o display %s" % name.decode())
        self.root = self.X.XDefaultRootWindow(self.d)
        self._a_client_list = self._intern("_NET_CLIENT_LIST")
        self._a_wm_class = self._intern("WM_CLASS")
        self._a_wm_state = self._intern("_NET_WM_STATE")
        self._a_fullscreen = self._intern("_NET_WM_STATE_FULLSCREEN")

    def _intern(self, name):
        return self.X.XInternAtom(self.d, name.encode(), 0)

    def _prop(self, win, prop):
        """Devolve (lista_de_ints_ou_bytes, formato) ou (None, 0)."""
        a_type = C.c_ulong()
        a_fmt = C.c_int()
        n_items = C.c_ulong()
        b_after = C.c_ulong()
        data = C.POINTER(C.c_ubyte)()
        status = self.X.XGetWindowProperty(
            self.d, C.c_ulong(win), prop, 0, 1 << 20, 0, 0,
            C.byref(a_type), C.byref(a_fmt), C.byref(n_items),
            C.byref(b_after), C.byref(data),
        )
        if status != 0 or not data:
            return None, 0
        try:
            n = n_items.value
            if a_fmt.value == 32:
                arr = C.cast(data, C.POINTER(C.c_ulong))
                return [arr[i] for i in range(n)], 32
            return C.string_at(data, n), a_fmt.value
        finally:
            self.X.XFree(data)

    def windows(self):
        vals, fmt = self._prop(self.root, self._a_client_list)
        if not vals or fmt != 32:
            return []
        return list(vals)

    def class_of(self, win):
        vals, fmt = self._prop(win, self._a_wm_class)
        if isinstance(vals, bytes):
            return vals.replace(b"\0", b" ").decode("latin-1", "replace")
        return ""

    def is_fullscreen(self, win):
        vals, fmt = self._prop(win, self._a_wm_state)
        return bool(vals) and fmt == 32 and self._a_fullscreen in vals

    def request_fullscreen(self, win):
        ev = _XEvent()
        e = ev.xclient
        e.type = 33            # ClientMessage
        e.send_event = 1
        e.display = self.d
        e.window = C.c_ulong(win)
        e.message_type = self._a_wm_state
        e.format = 32
        e.data[0] = 1          # _NET_WM_STATE_ADD
        e.data[1] = self._a_fullscreen
        e.data[2] = 0
        e.data[3] = 1          # fonte normal (aplicativo)
        # SubstructureRedirectMask | SubstructureNotifyMask
        self.X.XSendEvent(self.d, self.root, 0, 0x180000, C.byref(ev))
        self.X.XFlush(self.d)

    def close(self):
        try:
            self.X.XCloseDisplay(self.d)
        except Exception:
            pass


def _alive(pid):
    if not pid:
        return True
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def main():
    ap = argparse.ArgumentParser(description="tela cheia EWMH para a janela do Sherex")
    ap.add_argument("--parent", type=int, default=0,
                    help="pid cuja vida limita a deste auxiliar (o umu-run)")
    ap.add_argument("--class", dest="klass", default="vodka",
                    help="trechos de WM_CLASS separados por '|' (padrao: vodka)")
    ap.add_argument("--display", default="", help="display X (padrao: $DISPLAY)")
    ap.add_argument("--interval", type=float, default=1.0,
                    help="segundos entre verificacoes (padrao: 1.0)")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()

    patterns = [p.strip().lower() for p in a.klass.split("|") if p.strip()]
    try:
        fs = Fullscreen(a.display)
    except Exception as exc:
        if not a.quiet:
            print("sherex-fullscreen: %s" % exc, file=sys.stderr)
        return 1

    anunciadas = set()
    try:
        while _alive(a.parent):
            for win in fs.windows():
                cls = fs.class_of(win).lower()
                if not any(p in cls for p in patterns):
                    continue
                if fs.is_fullscreen(win):
                    continue
                fs.request_fullscreen(win)
                if win not in anunciadas:
                    anunciadas.add(win)
                    if not a.quiet:
                        print("tela cheia pedida para 0x%x (%s)" % (win, cls.strip()),
                              file=sys.stderr)
            time.sleep(a.interval)
    except KeyboardInterrupt:
        pass
    finally:
        fs.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
