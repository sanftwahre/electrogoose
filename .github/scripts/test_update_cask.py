import unittest

from update_cask import update_cask


def cask(version, checksum, prefix="v"):
    return f'''cask "elgo" do
  version "{version}"
  sha256 "{checksum}"

  url "https://github.com/sanftwahre/electrogoose/releases/download/{prefix}#{{version}}/elgo-#{{version}}-macos-arm64.dmg"
  app "Elgo.app"
end
'''


class UpdateCaskTest(unittest.TestCase):
    current = cask("0.5.9", "a" * 64)

    def test_numeric_upgrade_and_both_tag_formats(self):
        for prefix in ("v", ""):
            updated = update_cask(self.current, prefix + "0.5.10", "b" * 64)
            self.assertEqual(updated, cask("0.5.10", "b" * 64, prefix))
            self.assertEqual(update_cask(updated, "v1.0.0", "c" * 64), cask("1.0.0", "c" * 64))

    def test_retry_and_out_of_order_release(self):
        self.assertEqual(update_cask(self.current, "v0.5.9", "a" * 64), self.current)
        self.assertEqual(update_cask(self.current, "v0.4.99", "b" * 64), self.current)

    def test_reject_conflicts_and_malformed_inputs(self):
        for tag, checksum in [
            ("v0.5.9", "b" * 64),
            ("0.5.9", "a" * 64),
            ("v0.6.0-rc1", "a" * 64),
            ("v0.6.0", ""),
            ("v0.6.0", "g" * 64),
        ]:
            with self.subTest(tag=tag, checksum=checksum), self.assertRaises(ValueError):
                update_cask(self.current, tag, checksum)

    def test_reject_unexpected_cask_structure(self):
        for text in [self.current * 2, self.current.replace("arm64", "x86_64")]:
            with self.assertRaises(ValueError):
                update_cask(text, "v0.6.0", "b" * 64)


if __name__ == "__main__":
    unittest.main()
