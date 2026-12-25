import unittest

from preflight import validate_branch_and_paths


class PreflightTests(unittest.TestCase):
    def test_blocks_main_and_forbidden_files(self) -> None:
        errs = validate_branch_and_paths("main", ["ROADMAP.md", "ir-private/test.dcp"])
        self.assertEqual(len(errs), 3)

    def test_allows_clean_feature_branch(self) -> None:
        errs = validate_branch_and_paths("feat/sam", ["crates/pipeline/src/ir_mix.rs"])
        self.assertEqual(errs, [])


if __name__ == "__main__":
    unittest.main()
