from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "rootfs/usr/local/lib"))

from tpv_tui.actions import set_gpu_mode, set_kiosk_nice
from tpv_tui.state import classify_chromium_flags, get_configured_nice, read_kiosk_env


class TestTpvTui(unittest.TestCase):
    def test_classify_chromium_flags(self) -> None:
        self.assertEqual(classify_chromium_flags("--disable-gpu"), "cpu")
        self.assertEqual(
            classify_chromium_flags("--use-angle=vulkan --enable-features=Vulkan"),
            "vulkan",
        )
        self.assertEqual(classify_chromium_flags("--ignore-gpu-blocklist"), "opengl")
        self.assertEqual(classify_chromium_flags(""), "opengl")

    def test_read_and_set_gpu_mode(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            env_file = Path(tmp) / "kiosk.env"
            env_file.write_text(
                'KIOSK_URL=https://erp.calantonia.cat/pos/ui/1\nKIOSK_CHROMIUM_FLAGS="--disable-gpu"\n',
                encoding="utf-8",
            )
            env = read_kiosk_env(env_file)
            self.assertEqual(classify_chromium_flags(env["KIOSK_CHROMIUM_FLAGS"]), "cpu")

            ok, _ = set_gpu_mode("vulkan", env_path=env_file)
            self.assertTrue(ok)
            env2 = read_kiosk_env(env_file)
            self.assertEqual(classify_chromium_flags(env2["KIOSK_CHROMIUM_FLAGS"]), "vulkan")
            self.assertEqual(env2["KIOSK_URL"], "https://erp.calantonia.cat/pos/ui/1")

    def test_set_and_read_kiosk_nice(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dropin = Path(tmp) / "tpv-kiosk.service.d" / "nice.conf"
            self.assertEqual(get_configured_nice(dropin), 0)

            ok, _ = set_kiosk_nice(True, dropin=dropin)
            self.assertTrue(ok)
            self.assertEqual(get_configured_nice(dropin), -5)

            ok, _ = set_kiosk_nice(False, dropin=dropin)
            self.assertTrue(ok)
            self.assertEqual(get_configured_nice(dropin), 0)


if __name__ == "__main__":
    unittest.main()
