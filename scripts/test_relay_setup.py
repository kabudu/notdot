"""Check personal relay setup without starting services or exposing a code."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


@unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "needs sh and OpenSSL")
class RelaySetup(unittest.TestCase):
    def test_private_setup_and_rotation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            setup = root / "setup.sh"
            shutil.copy(Path(__file__).resolve().parents[1] / "deploy/relay/setup.sh", setup)
            docker = root / "docker"
            docker.write_text("#!/bin/sh\nexit 0\n")
            docker.chmod(0o700)

            def call(*args):
                return subprocess.run(
                    ["sh", str(setup), *args], capture_output=True, text=True,
                    env={**os.environ, "PATH": directory + os.pathsep + os.environ["PATH"]},
                )

            host = "relay.example.test"
            config = root / ".env"

            def token():
                self.assertEqual(config.stat().st_mode & 0o777, 0o600)
                value = config.read_text().split("NOTDOT_RELAY_TOKEN=")[1].strip()
                self.assertRegex(value, "^[a-f0-9]{64}$")
                return value

            first = call(host)
            self.assertEqual(first.returncode, 0)
            old = token()
            self.assertNotIn(old, first.stdout + first.stderr)
            self.assertEqual(call(host, "--existing-proxy").returncode, 0)
            self.assertEqual(old, token())
            self.assertNotEqual(call("other.example.test", "--rotate").returncode, 0)
            self.assertEqual(old, token())
            rotated = call(host, "--rotate")
            self.assertEqual(rotated.returncode, 0)
            new = token()
            self.assertNotEqual(old, new)
            for secret in (old, new):
                self.assertNotIn(secret, rotated.stdout + rotated.stderr)
