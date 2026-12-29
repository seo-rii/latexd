import re
import unittest
from pathlib import Path


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = REPOSITORY_ROOT / ".github" / "workflows"
IGNORED_TEST = re.compile(r"#\[ignore\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async\s+)?fn\s+(\w+)")


def rust_sources() -> dict[Path, str]:
    return {
        path.relative_to(REPOSITORY_ROOT): path.read_text(encoding="utf-8")
        for path in sorted((REPOSITORY_ROOT / "crates").rglob("*.rs"))
    }


class CiWorkflowTests(unittest.TestCase):
    def setUp(self) -> None:
        self.push = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")
        self.nightly = (WORKFLOWS / "nightly.yml").read_text(encoding="utf-8")

    def test_push_job_runs_every_script_test_module(self) -> None:
        modules = {path.stem for path in Path(__file__).parent.glob("test_*.py")}

        self.assertEqual(set(re.findall(r"scripts\.tests\.(\w+)", self.push)), modules)

    def test_harness_checkout_and_reusable_jobs_share_a_single_pin(self) -> None:
        checkout = re.findall(r"repository: seo-rii/latexd-tests\n +ref: (\S+)", self.push)
        workflows = re.findall(r"uses: seo-rii/latexd-tests/[^@\s]+@(\S+)", self.push)
        revisions = re.findall(r"^ +suite_ref: (\S+)", self.push, re.MULTILINE)

        self.assertEqual(len(checkout), 2)
        self.assertRegex(checkout[0], r"^[0-9a-f]{40}$")
        self.assertEqual(checkout[1], checkout[0])
        self.assertEqual(workflows, [checkout[0]] * 3)
        self.assertEqual(revisions, workflows)

    def test_luatex_checks_use_their_own_profile_and_pinned_harness(self) -> None:
        job = re.search(r"(?ms)^  luatex:\n.*?(?=^  [\w-]+:|\Z)", self.push)
        self.assertIsNotNone(job)
        steps = job[0]
        self.assertNotIn("--features luatex", self.push[:job.start()] + self.push[job.end():])
        self.assertIn("repository: seo-rii/latexd-tests", steps)
        self.assertIn("path: luatex-suite", steps)
        self.assertIn("texlive-luatex", steps)
        self.assertIn("poppler-utils", steps)
        self.assertIn("kpsewhich cmr10.tfm", steps)
        self.assertIn("kpsewhich cmr10.pfb", steps)
        self.assertIn("kpsewhich plain.tex", steps)
        self.assertIn("kpsewhich luatex.ini", steps)
        self.assertIn("kpsewhich lualatex.ini", steps)
        self.assertIn("command -v luahbtex", steps)
        self.assertIn("lmodern", steps)
        self.assertIn("kpsewhich lmroman10-regular.otf", steps)
        self.assertIn("kpsewhich lmr10.pfb", steps)
        self.assertIn("kpsewhich ltluatex.tex", steps)
        self.assertIn("kpsewhich expl3.lua", steps)
        self.assertIn("kpsewhich language.dat.lua", steps)
        self.assertIn("cargo check --locked --workspace --all-features --all-targets", steps)
        self.assertIn("cargo test --locked -p tex-engine --features luatex --lib luatex", steps)
        self.assertIn("cargo test --locked -p tex-engine --features luatex --test luatex", steps)
        self.assertIn("--test luatex_catcodes --test luatex_attributes --test luatex_files", steps)
        self.assertIn("cargo build --locked -p tex-engine-wasi --example pkcheck", steps)
        self.assertIn("python3 luatex-suite/scripts/run_pk_checks.py --pkcheck target/debug/examples/pkcheck", steps)
        self.assertIn("--features luatex,opentype --test luatex_opentype --test luatex_font_table", steps)
        self.assertIn("run_metafont_checks.py --latexd . --pkcheck target/debug/examples/pkcheck --slopes", steps)
        self.assertLess(steps.index("node-version: 22"), steps.index("run_metafont_checks.py"))
        build = "cargo build --locked -p tex-engine --features luatex,opentype --example texrun"
        check = "python3 luatex-suite/scripts/run_luatex_checks.py --texrun target/debug/examples/texrun --plain --dvi --modules --luatex-format --ltluatex --scanners --expl3 --bare --lualatex-format --opentype"
        self.assertLess(steps.index(build), steps.index(check))

    def test_xetex_program_and_opentype_math_coverage(self) -> None:
        commands = re.sub(r" *\\\n +", " ", self.push)
        for folder in ("programs/xetex", "opentype"):
            self.assertRegex(
                commands, r"(?m)^ +python3 scripts/compare_tex_engine\.py --program xetex "
                rf"--binary target/debug/examples/texrun .*crates/tex-engine/tests/{folder}/\*\.tex\b")
        self.assertRegex(
            commands, r"(?m)^ +cargo test .* -p tex-engine --features opentype .*--test math_assembly\b")

    def test_every_ignored_rust_test_has_a_job(self) -> None:
        jobs = {name: None for name in re.findall(r"run_ignored_test\.py\s+(\w[\w:]+)", self.push)}
        jobs.update(re.findall(
            r"^ +test: (\S+)\n(?: +target: --test (\S+)\n)?", self.nightly, re.MULTILINE))
        selected = {name.rsplit("::", 1)[-1]: (name, jobs[name] or None) for name in jobs}

        sources = rust_sources()
        ignored = [(path, name) for path, text in sources.items()
                   for name in IGNORED_TEST.findall(text)]
        self.assertGreaterEqual(len(ignored), 7)
        self.assertEqual(set(selected), {name for _, name in ignored})
        for path, name in ignored:
            with self.subTest(test=name):
                full_name, target = selected[name]
                if path.parent == Path("crates/latexd/tests"):
                    self.assertEqual((full_name, target), (name, path.stem))
                else:
                    self.assertEqual(path.parent, Path("crates/latexd/src"))
                    self.assertIsNone(target)
                    # The file that declares the module gives the start of the name.
                    declaration = re.compile(rf"(?m)^(?:pub )?mod {path.stem};")
                    parents = [source.stem for source, text in sources.items()
                               if source.parent == path.parent and declaration.search(text)]
                    self.assertEqual(len(parents), 1)
                    prefix = "" if parents == ["lib"] else f"{parents[0]}::"
                    # An indented function belongs to the "tests" module inside the file.
                    inner = re.search(rf"(?m)^ +(?:async )?fn {name}\(", sources[path])
                    self.assertEqual(
                        full_name, f"{prefix}{path.stem}::{'tests::' if inner else ''}{name}")

    def test_every_nightly_variable_is_read_by_a_rust_test(self) -> None:
        sources = "".join(rust_sources().values())
        variables = set(re.findall(r"^ +(LATEXD_\w+):", self.nightly, re.MULTILINE))

        self.assertIn("LATEXD_MUTATIONS", variables)
        self.assertEqual([name for name in sorted(variables) if f'"{name}"' not in sources], [])

    def test_nightly_is_scheduled_read_only_pinned_and_bounded(self) -> None:
        self.assertRegex(self.nightly, r"(?m)^  schedule:\n    - cron: ")
        self.assertRegex(self.nightly, r"(?m)^  workflow_dispatch:")
        self.assertRegex(self.nightly, r"(?m)^permissions:\n  contents: read\n\n")
        self.assertEqual(self.nightly.count("permissions:"), 1)
        actions = re.findall(r"uses: (\S+)", self.nightly)
        self.assertTrue(actions)
        for action in actions:
            self.assertRegex(action, r"^[\w./-]+@[0-9a-f]{40}$")
        jobs = self.nightly.split("\njobs:\n", 1)[1]
        self.assertEqual(jobs.count("\n    runs-on: "), jobs.count("\n    timeout-minutes: "))


if __name__ == "__main__":
    unittest.main()
