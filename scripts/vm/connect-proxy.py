#!/usr/bin/env python3
"""HTTP CONNECT proxy shim for ssh ProxyCommand.

Reads the proxy host (and optional credentials) from HTTPS_PROXY and
connects to the tunnel proxy port EVE_PROXY_PORT (default 3130;
EVE_CONNECT_PROXY_PORT, the former name, is still honoured as a
fallback, an empty value counts as absent).
Usage: connect-proxy.py <target-host> <target-port>
Le port cible est validé (1-65535) et la lecture de l'en-tête de
réponse CONNECT a une deadline totale de 30 s (pas seulement un
timeout par recv) ; une fois le tunnel établi, plus de timeout.
"""
import base64
import os
import socket
import sys
import threading
import time
from contextlib import suppress
from urllib.parse import urlsplit

DEFAULT_PROXY_PORT = 3130
MAX_HEADER_BYTES = 8192
HEADER_TIMEOUT_SECONDS = 30.0


def proxy_port(env):
    """Port du proxy tunnel : EVE_PROXY_PORT, repli ancien nom, 3130."""
    raw = env.get("EVE_PROXY_PORT") or env.get("EVE_CONNECT_PROXY_PORT")
    if not raw:
        return DEFAULT_PROXY_PORT
    try:
        port = int(raw)
    except ValueError:
        raise ValueError(f"port invalide: {raw!r}") from None
    if not 1 <= port <= 65535:
        raise ValueError(f"port invalide (hors plage): {raw!r}")
    return port


def read_connect_response(sock, timeout=HEADER_TIMEOUT_SECONDS,
                          clock=time.monotonic):
    """Lit l'en-tête de réponse CONNECT (borné à 8192 octets).

    Deadline totale de ``timeout`` secondes sur toute la lecture :
    un proxy qui goutte l'en-tête octet par octet ne peut pas
    prolonger l'attente indéfiniment (chaque recv reçoit le temps
    restant). Retourne les octets déjà reçus après l'en-tête
    (début du tunnel). Lève ConnectionError si le proxy ferme,
    refuse (non-200), envoie un en-tête trop grand ou dépasse la
    deadline.
    """
    if timeout <= 0:
        raise ValueError("timeout d'en-tête CONNECT invalide")
    deadline = clock() + timeout
    buf = b""
    while b"\r\n\r\n" not in buf:
        if len(buf) >= MAX_HEADER_BYTES:
            raise ConnectionError("en-tête de réponse CONNECT trop grand")
        remaining = deadline - clock()
        if remaining <= 0:
            raise ConnectionError(
                "délai de réponse CONNECT dépassé (en-tête incomplet)"
            )
        sock.settimeout(remaining)
        try:
            chunk = sock.recv(min(4096, MAX_HEADER_BYTES - len(buf)))
        except TimeoutError:
            raise ConnectionError(
                "délai de réponse CONNECT dépassé (en-tête incomplet)"
            ) from None
        if not chunk:
            raise ConnectionError("proxy fermé pendant CONNECT")
        buf += chunk
    head, rest = buf.split(b"\r\n\r\n", 1)
    if b" 200 " not in head.split(b"\r\n", 1)[0]:
        raise ConnectionError("CONNECT refusé par le proxy")
    return rest


def establish(env, target_host, target_port, connector=None):
    """Ouvre le tunnel CONNECT, retourne (socket, octets déjà reçus).

    L'hôte (et les identifiants éventuels) du proxy viennent de
    HTTPS_PROXY, le port de proxy_port(). Le timeout de connexion est
    levé une fois le tunnel établi : la session SSH peut durer.
    """
    if not isinstance(target_port, int) or isinstance(target_port, bool) \
            or not 1 <= target_port <= 65535:
        raise ValueError(f"port cible invalide (hors plage): {target_port!r}")
    parts = urlsplit(env.get("HTTPS_PROXY", ""))
    if not parts.hostname:
        raise ValueError("HTTPS_PROXY absent ou sans hôte")
    port = proxy_port(env)
    if connector is None:
        def connector(host, proxy, timeout):
            return socket.create_connection((host, proxy), timeout=timeout)

    sock = connector(parts.hostname, port, 30)
    auth = ""
    if parts.username:
        creds = f"{parts.username}:{parts.password or ''}".encode()
        auth = f"Proxy-Authorization: Basic {base64.b64encode(creds).decode()}\r\n"
    try:
        sock.sendall(
            f"CONNECT {target_host}:{target_port} HTTP/1.1\r\n"
            f"Host: {target_host}:{target_port}\r\n{auth}\r\n".encode()
        )
        rest = read_connect_response(sock)
    except BaseException:
        with suppress(OSError):
            sock.close()
        raise
    # Tunnel établi : plus aucun timeout (la deadline d'en-tête ne
    # s'applique pas à la session SSH qui suit).
    sock.settimeout(None)
    return sock, rest


def pump(src, dst, sock):
    with suppress(OSError, ValueError):
        while True:
            data = src.read1(65536) if hasattr(src, "read1") else src.recv(65536)
            if not data:
                break
            if hasattr(dst, "sendall"):
                dst.sendall(data)
            else:
                dst.write(data)
                dst.flush()
    with suppress(OSError):
        sock.close()


def main(argv):
    if len(argv) != 3:
        print("usage: connect-proxy.py <target-host> <target-port>", file=sys.stderr)
        return 1
    try:
        target_port = int(argv[2])
    except ValueError:
        print("connect-proxy: port invalide", file=sys.stderr)
        return 1
    if not 1 <= target_port <= 65535:
        print("connect-proxy: port invalide (hors plage 1-65535)",
              file=sys.stderr)
        return 1
    try:
        sock, rest = establish(os.environ, argv[1], target_port)
    except ValueError as exc:
        # Port illisible ou HTTPS_PROXY absent : message clair, pas de
        # traceback dans le ProxyCommand de ssh.
        print(f"connect-proxy: {exc}", file=sys.stderr)
        return 1
    except (ConnectionError, OSError) as exc:
        print(f"connect-proxy: {exc}", file=sys.stderr)
        return 1
    if rest:
        sys.stdout.buffer.write(rest)
        sys.stdout.buffer.flush()
    thread = threading.Thread(
        target=pump, args=(sys.stdin.buffer, sock, sock), daemon=True
    )
    thread.start()
    pump(sock, sys.stdout.buffer, sock)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
