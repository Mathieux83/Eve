#!/usr/bin/env python3
"""Tests unitaires de connect-proxy.py — aucun réseau réel.

Le module est chargé depuis le fichier voisin (nom avec tiret) ; les
sockets sont des fakes en mémoire. Lançable par
``python3 -m unittest discover -s scripts/vm/tests -p 'test_*.py'``
(comme en CI) ou directement.
"""

import importlib.util
import os
import subprocess
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "..", "connect-proxy.py")


def load_module():
    spec = importlib.util.spec_from_file_location("connect_proxy", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


cp = load_module()


class FakeSocket:
    """Socket factice : réponses scriptées, appels enregistrés."""

    def __init__(self, chunks):
        self._chunks = list(chunks)
        self.sent = b""
        self.timeouts = []
        self.closed = False
        self.recv_sizes = []

    def recv(self, size):
        self.recv_sizes.append(size)
        if not self._chunks:
            return b""
        chunk = self._chunks.pop(0)
        if len(chunk) > size:  # respecter la borne demandée
            self._chunks.insert(0, chunk[size:])
            chunk = chunk[:size]
        return chunk

    def sendall(self, data):
        self.sent += data

    def settimeout(self, value):
        self.timeouts.append(value)

    def close(self):
        self.closed = True


class ProxyPortTests(unittest.TestCase):
    def test_defaut_3130(self):
        self.assertEqual(cp.proxy_port({}), 3130)

    def test_eve_proxy_port_prioritaire(self):
        env = {"EVE_PROXY_PORT": "4000", "EVE_CONNECT_PROXY_PORT": "5000"}
        self.assertEqual(cp.proxy_port(env), 4000)

    def test_ancien_nom_en_repli(self):
        self.assertEqual(cp.proxy_port({"EVE_CONNECT_PROXY_PORT": "5000"}), 5000)

    def test_vide_vaut_absent(self):
        self.assertEqual(cp.proxy_port({"EVE_PROXY_PORT": ""}), 3130)
        self.assertEqual(cp.proxy_port({"EVE_CONNECT_PROXY_PORT": ""}), 3130)
        env = {"EVE_PROXY_PORT": "", "EVE_CONNECT_PROXY_PORT": "5000"}
        self.assertEqual(cp.proxy_port(env), 5000)

    def test_invalide_refuse(self):
        for bad in ("abc", "0", "-1", "65536", "3.5"):
            with self.assertRaises(ValueError, msg=bad):
                cp.proxy_port({"EVE_PROXY_PORT": bad})


class ReadResponseTests(unittest.TestCase):
    def test_200_et_reste_preserve(self):
        sock = FakeSocket([b"HTTP/1.1 200 OK\r\n\r\nRESTE"])
        self.assertEqual(cp.read_connect_response(sock), b"RESTE")

    def test_200_en_plusieurs_chunks(self):
        sock = FakeSocket([b"HTTP/1.1 200 ", b"OK\r\nX: y\r\n", b"\r\nabc"])
        self.assertEqual(cp.read_connect_response(sock), b"abc")

    def test_non_200_refuse(self):
        sock = FakeSocket([b"HTTP/1.1 403 Forbidden\r\n\r\n"])
        with self.assertRaises(ConnectionError):
            cp.read_connect_response(sock)

    def test_fermeture_avant_fin_refusee(self):
        sock = FakeSocket([b"HTTP/1.1 200 OK\r\n"])
        with self.assertRaises(ConnectionError):
            cp.read_connect_response(sock)

    def test_entete_borne_a_8192(self):
        # 9000 octets sans terminateur : refus, sans tout consommer.
        sock = FakeSocket([b"X" * 9000])
        with self.assertRaises(ConnectionError):
            cp.read_connect_response(sock)
        self.assertTrue(all(size <= 8192 for size in sock.recv_sizes))

    def test_deadline_totale_malgre_goutte_a_goutte(self):
        # Chaque recv réussit (1 octet) mais l'horloge avance de
        # 10 s par recv : la deadline totale de 30 s doit couper,
        # là où un timeout par recv laisserait durer indéfiniment.
        now = [1000.0]

        class DripSocket(FakeSocket):
            def recv(self, size):
                now[0] += 10.0
                return b"X"

        sock = DripSocket([])
        with self.assertRaises(ConnectionError):
            cp.read_connect_response(
                sock, timeout=30.0, clock=lambda: now[0]
            )
        # Temps restant décroissant passé à settimeout.
        self.assertEqual(sock.timeouts, [30.0, 20.0, 10.0])

    def test_deadline_recv_timeout_converti(self):
        class TimeoutSocket(FakeSocket):
            def recv(self, size):
                raise TimeoutError("trop lent")

        with self.assertRaises(ConnectionError):
            cp.read_connect_response(TimeoutSocket([]))

    def test_timeout_invalide_refuse(self):
        with self.assertRaises(ValueError):
            cp.read_connect_response(FakeSocket([]), timeout=0)


class EstablishTests(unittest.TestCase):
    def _establish(self, env, chunks):
        sock = FakeSocket(chunks)
        calls = []

        def connector(host, port, timeout):
            calls.append((host, port, timeout))
            return sock

        result = cp.establish(env, "cible.exemple", 22, connector=connector)
        return sock, calls, result

    def test_connect_puis_timeout_leve(self):
        env = {"HTTPS_PROXY": "http://proxy.exemple:9999"}
        sock, calls, (got, rest) = self._establish(
            env, [b"HTTP/1.1 200 OK\r\n\r\n"]
        )
        self.assertIs(got, sock)
        self.assertEqual(rest, b"")
        # Hôte du proxy lu dans HTTPS_PROXY, port EVE_PROXY_PORT (défaut).
        self.assertEqual(calls, [("proxy.exemple", 3130, 30)])
        self.assertIn(b"CONNECT cible.exemple:22 HTTP/1.1\r\n", sock.sent)
        # Pendant l'en-tête, deadline totale (<= 30 s) ; après le
        # CONNECT réussi, plus de timeout sur le tunnel.
        self.assertTrue(sock.timeouts)
        self.assertTrue(
            all(t is None or 0 < t <= 30 for t in sock.timeouts)
        )
        self.assertIsNone(sock.timeouts[-1])

    def test_port_unifie_et_auth(self):
        env = {
            "HTTPS_PROXY": "http://user:pass@proxy.exemple",
            "EVE_PROXY_PORT": "4000",
        }
        sock, calls, _ = self._establish(env, [b"HTTP/1.1 200 OK\r\n\r\n"])
        self.assertEqual(calls[0][1], 4000)
        self.assertIn(b"Proxy-Authorization: Basic ", sock.sent)

    def test_port_cible_hors_plage_refuse_sans_connexion(self):
        def connector(host, port, timeout):  # pragma: no cover
            raise AssertionError("aucune connexion attendue")

        env = {"HTTPS_PROXY": "http://proxy.exemple"}
        for bad in (0, -1, 65536, 999999):
            with self.assertRaises(ValueError, msg=str(bad)):
                cp.establish(env, "cible.exemple", bad,
                             connector=connector)

    def test_echec_connect_ferme_socket(self):
        fake = FakeSocket([b"HTTP/1.1 403 Forbidden\r\n\r\n"])

        def connector(host, port, timeout):
            return fake

        env = {"HTTPS_PROXY": "http://proxy.exemple"}
        with self.assertRaises(ConnectionError):
            cp.establish(env, "cible.exemple", 22, connector=connector)
        self.assertTrue(fake.closed)
        self.assertNotIn(None, fake.timeouts)

    def test_https_proxy_absent_refuse_sans_connexion(self):
        def connector(host, port, timeout):  # pragma: no cover
            raise AssertionError("aucune connexion attendue")

        with self.assertRaises(ValueError):
            cp.establish({}, "cible.exemple", 22, connector=connector)


class CliTests(unittest.TestCase):
    def run_cli(self, args, env_extra):
        env = dict(os.environ)
        env.pop("HTTPS_PROXY", None)
        env.update(env_extra)
        return subprocess.run(
            [sys.executable, SCRIPT, *args],
            capture_output=True,
            text=True,
            env=env,
            timeout=10,
            check=False,
        )

    def test_usage_sans_arguments(self):
        proc = self.run_cli([], {})
        self.assertEqual(proc.returncode, 1)
        self.assertIn("usage:", proc.stderr)

    def test_port_invalide_sans_reseau(self):
        proc = self.run_cli(
            ["cible.exemple", "22"],
            {"HTTPS_PROXY": "http://proxy.exemple", "EVE_PROXY_PORT": "abc"},
        )
        self.assertEqual(proc.returncode, 1)
        self.assertIn("port invalide", proc.stderr)

    def test_port_cible_hors_plage_sans_reseau(self):
        for bad in ("0", "-1", "65536", "999999", "abc"):
            proc = self.run_cli(
                ["cible.exemple", bad],
                {"HTTPS_PROXY": "http://proxy.exemple"},
            )
            self.assertEqual(proc.returncode, 1, msg=bad)
            self.assertIn("port invalide", proc.stderr, msg=bad)


if __name__ == "__main__":
    unittest.main()
