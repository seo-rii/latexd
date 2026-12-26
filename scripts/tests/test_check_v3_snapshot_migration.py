import unittest

from scripts.check_v3_snapshot_migration import cargo_build_command, validate_pre_reader_results


EXPECTED_RESULTS = {
    "raw_field_only": {
        "accepted": True,
        "muskip_field_preserved": False,
        "output": "R",
    },
    "checkpoint_versioned_only": {
        "accepted": True,
        "replay_safe": False,
    },
    "checkpoint_dual_lane": {
        "accepted": True,
        "replay_safe": True,
    },
    "raw_versioned_document": {
        "accepted": False,
    },
    "canonical_muskip_document_to_pre_reader": {
        "accepted": False,
    },
    "candidate_legacy_bundle_to_pre_reader": {
        "accepted": True,
        "replay_safe": True,
        "versioned_field_present": False,
        "muskip_field_present": False,
    },
    "candidate_envelope_to_pre_reader": {
        "accepted": True,
        "replay_safe": True,
        "output": "R",
        "versioned_field_present": False,
        "muskip_field_present": False,
    },
    "pre_reader_envelope_to_candidate": {
        "accepted": True,
        "replay_safe": False,
        "raw_output": "R",
    },
    "pre_reader_envelope_reuse": {"reuse": "miss", "reason": "unreadable"},
    "candidate_versioned_envelope": {
        "reuse": "hit",
        "replay_safe": True,
        "output": "R",
    },
    "candidate_supported_muskip_capability_envelope": {
        "reuse": "hit",
        "replay_safe": True,
        "selected": True,
        "raw_output": "[2.5mu][3mu][3mu]",
    },
    "candidate_stale_muskip_identity_envelope": {
        "reuse": "hit",
        "replay_safe": False,
        "selected": False,
        "raw_output": "[2.5mu][3mu][3mu]",
    },
    "supported_muskip_envelope_to_pre_reader": {
        "accepted": True,
        "replay_safe": False,
        "output": None,
    },
    "candidate_duplicate_muskip_member_envelope": {
        "reuse": "miss",
        "reason": "unreadable",
    },
    "candidate_dual_lane_envelope": {"reuse": "miss", "reason": "unreadable"},
    "candidate_unsupported_capability_envelope": {
        "reuse": "miss",
        "reason": "unreadable",
    },
    "candidate_malformed_document_envelope": {
        "reuse": "miss",
        "reason": "unreadable",
    },
}


class V3SnapshotMigrationBaselineTests(unittest.TestCase):
    def test_release_build_command_pins_profile_and_target(self) -> None:
        command = cargo_build_command(
            "/tmp/harness/Cargo.toml",
            features=["candidate"],
            cargo_profile="release",
            target="x86_64-unknown-linux-gnu",
        )

        self.assertEqual(
            command,
            [
                "cargo",
                "build",
                "--quiet",
                "--locked",
                "--release",
                "--target",
                "x86_64-unknown-linux-gnu",
                "--manifest-path",
                "/tmp/harness/Cargo.toml",
                "--features",
                "candidate",
            ],
        )

    def test_accepts_exact_pre_reader_characterization(self) -> None:
        self.assertEqual(validate_pre_reader_results(EXPECTED_RESULTS), [])

    def test_rejects_field_only_probe_that_preserves_unknown_state(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["raw_field_only"]["muskip_field_preserved"] = True

        violations = validate_pre_reader_results(results)

        self.assertTrue(any("raw_field_only" in item for item in violations))

    def test_rejects_versioned_only_checkpoint_that_old_reader_replays(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["checkpoint_versioned_only"]["replay_safe"] = True

        violations = validate_pre_reader_results(results)

        self.assertTrue(any("checkpoint_versioned_only" in item for item in violations))

    def test_rejects_dual_lane_checkpoint_that_old_reader_does_not_replay(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["checkpoint_dual_lane"]["replay_safe"] = False

        violations = validate_pre_reader_results(results)

        self.assertTrue(any("checkpoint_dual_lane" in item for item in violations))

    def test_rejects_versioned_document_that_old_raw_reader_accepts(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["raw_versioned_document"]["accepted"] = True

        violations = validate_pre_reader_results(results)

        self.assertTrue(any("raw_versioned_document" in item for item in violations))

    def test_rejects_candidate_bundle_that_exposes_the_versioned_lane(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["candidate_legacy_bundle_to_pre_reader"][
            "versioned_field_present"
        ] = True

        violations = validate_pre_reader_results(results)

        self.assertTrue(
            any("candidate_legacy_bundle_to_pre_reader" in item for item in violations)
        )

    def test_rejects_candidate_production_envelope_that_old_reader_cannot_replay(
        self,
    ) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["candidate_envelope_to_pre_reader"]["replay_safe"] = False

        violations = validate_pre_reader_results(results)

        self.assertTrue(any("candidate_envelope_to_pre_reader" in item for item in violations))

    def test_rejects_replay_with_a_stale_epoch_or_mismatched_state(self) -> None:
        for probe in (
            "pre_reader_envelope_to_candidate",
            "candidate_stale_muskip_identity_envelope",
        ):
            with self.subTest(probe=probe):
                results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
                results[probe]["replay_safe"] = True
                self.assertTrue(any(probe in item for item in validate_pre_reader_results(results)))

    def test_rejects_reuse_of_pre_reader_envelope(self) -> None:
        probe = "pre_reader_envelope_reuse"
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results[probe] = {"reuse": "hit"}
        self.assertTrue(any(probe in item for item in validate_pre_reader_results(results)))

    def test_requires_replay_with_matching_muskip_state(self) -> None:
        probe = "candidate_supported_muskip_capability_envelope"
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results[probe]["replay_safe"] = False
        self.assertTrue(any(probe in item for item in validate_pre_reader_results(results)))

    def test_rejects_invalid_envelope_that_escapes_as_a_load_error(self) -> None:
        results = {name: result.copy() for name, result in EXPECTED_RESULTS.items()}
        results["candidate_unsupported_capability_envelope"] = {"reuse": "error"}

        violations = validate_pre_reader_results(results)

        self.assertTrue(
            any("candidate_unsupported_capability_envelope" in item for item in violations)
        )


if __name__ == "__main__":
    unittest.main()
