//! Core human-outcome acceptance, independent of interface rendering.
use eml_core::{
    AddressState, CleanupReceipt, CleanupState, NamespaceObservation, PlanAction, SyncMethod,
    SyncReceipt, SyncState, vocabulary::*,
};
fn facts() -> OutcomeFacts {
    let synced = SyncReceipt {
        method: SyncMethod::Fsync,
        state: SyncState::Succeeded,
        native_code: None,
    };
    OutcomeFacts {
        result: ResultKind::Created,
        plan: None,
        publication: Publication::Published,
        address: AddressState::Verified,
        candidate_identity_known: true,
        final_readback: Some(true),
        file_sync: Some(synced),
        namespace_sync: NamespaceObservation {
            receipt: Some(synced),
            required_edges: 1,
            completed_edges: 1,
            failed_edge_index: None,
        },
        cleanup: CleanupReceipt {
            state: CleanupState::Complete,
            residual_name: None,
            native_code: None,
        },
        existing: None,
        error: None,
        related_resources: true,
        content_changed: false,
    }
}
fn display_name(filename: Option<&str>, reason: eml_core::RemovalReason, media: &str) -> String {
    part_name(&eml_core::RemovedPart {
        section: "1".into(),
        content_type: media.into(),
        filename: filename.map(Into::into),
        bytes: 0,
        reason,
    })
    .to_string()
}

#[test]
fn counts_follow_mime_reasons_and_keep_non_attachment_changes() {
    let body =
        "Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain\n\nbody\n";
    let attachment = "--b\nContent-Disposition: attachment; filename=x\n\nabc\n";
    let other = "--b\nContent-Type: application/octet-stream\n\nabc\n";
    for (part, tail, count) in [
        ("", "", "0 attachments"),
        (attachment, "end", "1 attachment and 1 other removal"),
        ("", "end", "1 other removal"),
        (other, "end", "2 other removals"),
    ] {
        let mail = format!("{body}{part}--b--\n{tail}");
        let prepared = eml_core::prepare_message(mail.as_bytes(), &Default::default()).unwrap();
        let removed = Removals::from_parts(prepared.removed());
        assert_eq!(removed.counts(), count);
        // Entity accounting includes its headers but excludes "--b\n" and framing LF.
        assert_eq!(
            removed.bytes,
            (part.len().saturating_sub(5) + tail.len()) as u64
        );
        if !tail.is_empty() {
            assert_eq!(
                Outcome::from(&facts(), prepared.removed().len()),
                Outcome::CopySaved
            );
        }
    }
    let related = b"Content-Type: multipart/related; boundary=b\n\n--b\nContent-Type: text/html\n\nbody\n--b\nContent-Type: image/png\n\nabc\n--b--\n";
    let prepared = eml_core::prepare_message(related, &Default::default()).unwrap();
    assert_eq!(
        Removals::from_parts(prepared.removed()).counts(),
        "1 other removal"
    );
}

#[test]
fn outcomes_preserve_qualified_rules_and_typed_failures() {
    let mut f = facts();
    assert_eq!(Outcome::from(&f, 1), Outcome::CopySaved);
    assert_eq!(Outcome::from(&f, 0), Outcome::CopiedAsIs);
    f.result = ResultKind::Planned;
    f.publication = Publication::NotPublished;
    f.file_sync = None;
    f.namespace_sync = NamespaceObservation {
        receipt: None,
        required_edges: 0,
        completed_edges: 0,
        failed_edge_index: None,
    };
    f.plan = Some(PlanAction::Create);
    assert_eq!(Outcome::from(&f, 1), Outcome::Ready);
    assert_eq!(Outcome::from(&f, 0), Outcome::NothingToRemove);
    let good = facts();
    f.existing = Some(ExistingFacts {
        identity_known: true,
        bytes_equal: Some(true),
        stable: true,
        address: AddressState::Verified,
        file_sync: None,
        namespace_sync: f.namespace_sync,
    });
    f.plan = Some(PlanAction::VerifyExisting);
    assert_eq!(Outcome::from(&f, 1), Outcome::WillVerify);
    f.result = ResultKind::Existing;
    f.plan = None;
    f.existing.as_mut().unwrap().file_sync = good.file_sync;
    f.existing.as_mut().unwrap().namespace_sync = good.namespace_sync;
    assert_eq!(Outcome::from(&f, 1), Outcome::AlreadyExists);
    f.result = ResultKind::Failed;
    f.error = Some(eml_core::ErrorCode::ExistingSyncFailed);
    assert_eq!(Outcome::from(&f, 1), Outcome::NeedsChecking);
    f.existing = None;
    for code in eml_core::ErrorCode::ALL {
        f.error = Some(*code);
        let outcome = Outcome::from(&f, 1);
        assert_eq!(
            outcome,
            if *code == eml_core::ErrorCode::Interrupted {
                Outcome::NotProcessed
            } else {
                Outcome::Failed(*code)
            }
        );
        assert!(!outcome.label().is_empty());
        assert!(!outcome.explanation().is_empty());
        assert!(!RunFailure(*code).explanation().is_empty());
    }
    f.publication = Publication::Unknown;
    f.error = Some(eml_core::ErrorCode::WriteFailed);
    assert_eq!(Outcome::from(&f, 1), Outcome::Unknown);
    f.publication = Publication::Published;
    assert_eq!(Outcome::from(&f, 1), Outcome::NeedsChecking);
    f.result = ResultKind::Created;
    assert_eq!(Outcome::from(&f, 1), Outcome::Unknown);
}
#[test]
fn totals_sizes_and_unnamed_parts() {
    for (n, expected) in [
        (999, "999 B"),
        (1000, "1.0 kB"),
        (1_000_000, "1.0 MB"),
        (1_000_000_000, "1.0 GB"),
    ] {
        assert_eq!(format_bytes(n), expected);
    }
    assert_eq!(
        display_name(None, eml_core::RemovalReason::RelatedResource, "image/png"),
        "Inline image"
    );
    assert_eq!(
        display_name(
            Some("photo.png"),
            eml_core::RemovalReason::RelatedResource,
            "image/png"
        ),
        "photo.png"
    );
    for (content_type, expected) in [
        ("Text/Calendar", "Calendar invite"),
        ("application/pdf", "Other content"),
    ] {
        assert_eq!(
            part_kind(eml_core::RemovalReason::NonBodyPart, content_type),
            expected
        );
    }
    let totals = BatchTotals::from(
        [
            (Outcome::Ready, 2, 1, 600),
            (Outcome::CopySaved, 3, 2, 700),
            (Outcome::Failed(eml_core::ErrorCode::Malformed), 0, 0, 0),
            (Outcome::Unknown, 0, 0, 0),
            (Outcome::AlreadyExists, 4, 3, 100),
            (Outcome::NotProcessed, 0, 0, 0),
        ]
        .map(|(outcome, attachments, other, bytes)| {
            (
                Some(outcome),
                Removals {
                    attachments,
                    other,
                    bytes,
                },
            )
        }),
        0,
    );
    assert_eq!(
        (
            totals.emails,
            totals.removals.attachments,
            totals.removals.other,
            totals.removals.bytes,
            totals.problems()
        ),
        (6, 5, 3, 1300, 2)
    );
    assert_eq!(totals.count(Outcome::Ready), 1);
}

#[test]
fn unresolved_emails_have_no_invented_terminal_outcome() {
    let totals = BatchTotals::from([(None, Removals::default())], 0);
    assert_eq!(totals.emails, 1);
    assert!(totals.counts.is_empty());
    assert_eq!(totals.problems(), 0);
    let mut f = facts();
    f.result = ResultKind::Failed;
    f.publication = Publication::NotPublished;
    f.error = None;
    assert_eq!(Outcome::from(&f, 0), Outcome::Unknown);
}

#[test]
fn field_whitespace_names_keep_decoded_spelling() {
    use eml_core::RemovalReason;
    assert_eq!(
        display_name(Some("   "), RemovalReason::Attachment, "application/pdf"),
        "   "
    );
    assert_eq!(
        display_name(
            Some("\u{2003}\u{00a0}"),
            RemovalReason::RelatedResource,
            "image/png"
        ),
        "\u{2003}\u{00a0}"
    );
    assert_eq!(
        display_name(
            Some(" report.pdf "),
            RemovalReason::Attachment,
            "application/pdf"
        ),
        " report.pdf "
    );
}

#[test]
fn field_incomplete_qualification_does_not_invent_a_new_write() {
    let mut existing = facts();
    existing.result = ResultKind::Failed;
    existing.publication = Publication::NotPublished;
    existing.error = Some(eml_core::ErrorCode::ExistingSyncFailed);
    existing.existing = Some(ExistingFacts {
        identity_known: true,
        bytes_equal: Some(true),
        stable: true,
        address: AddressState::Verified,
        file_sync: None,
        namespace_sync: NamespaceObservation {
            receipt: None,
            required_edges: 0,
            completed_edges: 0,
            failed_edge_index: None,
        },
    });
    let outcome = Outcome::from(&existing, 1);
    assert_eq!(outcome, Outcome::NeedsChecking);
    let meaning = classify(&existing);
    assert!(
        meaning
            .consequences
            .contains(&eml_core::vocabulary::Consequence::NoPublication)
    );
    assert!(
        meaning
            .consequences
            .contains(&eml_core::vocabulary::Consequence::ExistingUnqualified)
    );
    assert_eq!(
        outcome.explanation(),
        "A copy exists, but the final checks didn’t complete. Check the save folder, then try again. Existing copies are never replaced."
    );
}

#[test]
fn completed_cleanup_with_a_native_error_is_not_reported_as_unconfirmed() {
    use eml_core::vocabulary::Consequence;
    let mut f = facts();
    f.result = ResultKind::Failed;
    f.publication = Publication::NotPublished;
    f.error = Some(eml_core::ErrorCode::CleanupFailed);
    f.cleanup.state = eml_core::CleanupState::Complete;
    f.cleanup.native_code = Some(5);
    let meaning = classify(&f);
    assert!(
        !meaning
            .consequences
            .iter()
            .any(|c| c.text().contains("could not be established"))
    );
    assert!(meaning.consequences.iter().any(|c| c.text()
        == "A temporary file was removed, but the system reported an error. See the details."));
    assert_eq!(
        Outcome::from(&f, 0),
        Outcome::Failed(eml_core::ErrorCode::CleanupFailed)
    );

    f.cleanup.native_code = None;
    assert!(
        !classify(&f)
            .consequences
            .contains(&Consequence::CleanupCompletedWithError)
    );

    f.cleanup.native_code = Some(5);
    f.cleanup.residual_name = Some("remaining.tmp".into());
    let contradictory = classify(&f);
    assert!(
        contradictory
            .consequences
            .contains(&Consequence::UnknownCleanup)
    );
    assert!(
        !contradictory
            .consequences
            .contains(&Consequence::CleanupCompletedWithError)
    );
}

#[test]
fn remaining_work_and_explicitly_interrupted_items_are_counted_once() {
    let totals = BatchTotals::from([(Some(Outcome::NotProcessed), Removals::default())], 4);
    assert_eq!(totals.emails, 5);
    assert_eq!(totals.count(Outcome::NotProcessed), 5);
    assert_eq!(totals.problems(), 0);
}

#[test]
fn comparison_plans_require_stable_known_unattempted_observations() {
    let no_sync = eml_core::NamespaceObservation {
        receipt: None,
        required_edges: 0,
        completed_edges: 0,
        failed_edge_index: None,
    };
    let mut f = facts();
    f.result = ResultKind::Planned;
    f.publication = Publication::NotPublished;
    f.plan = Some(eml_core::PlanAction::VerifyExisting);
    f.file_sync = None;
    f.namespace_sync = no_sync;
    f.existing = Some(ExistingFacts {
        identity_known: true,
        bytes_equal: Some(true),
        stable: true,
        address: AddressState::NotChecked,
        file_sync: None,
        namespace_sync: no_sync,
    });
    assert_eq!(classify(&f).kind, MeaningKind::Comparison);
    for property in 0..4 {
        let mut bad = f.clone();
        let existing = bad.existing.as_mut().unwrap();
        match property {
            0 => existing.identity_known = false,
            1 => existing.stable = false,
            2 => existing.namespace_sync.required_edges = 1,
            _ => existing.file_sync = facts().file_sync,
        }
        assert_eq!(
            classify(&bad).kind,
            MeaningKind::Unestablished,
            "{property}"
        );
    }
}

#[test]
fn preview_offers_and_complete_results_are_domain_decisions_not_tones() {
    assert!(can_offer_copy([Outcome::Ready], None));
    assert!(can_offer_copy([Outcome::Unknown], None));
    assert!(can_offer_copy([Outcome::NotProcessed], None));
    assert!(!can_offer_copy(
        [Outcome::Failed(eml_core::ErrorCode::Malformed)],
        None
    ));
    assert!(!can_offer_copy(
        [],
        Some(eml_core::ErrorCode::InputAdmissionFailed)
    ));
    for error in [
        eml_core::ErrorCode::NoInputs,
        eml_core::ErrorCode::InputLimitExceeded,
        eml_core::ErrorCode::OutputOverlap,
    ] {
        assert!(!can_offer_copy([Outcome::Ready], Some(error)));
    }
    assert!(results_cover_inventory(true, false, 0, None));
    assert!(results_cover_inventory(
        true,
        false,
        0,
        Some(eml_core::ErrorCode::NoInputs)
    ));
    for (complete, interrupted, remaining, error) in [
        (false, false, 0, None),
        (true, true, 0, None),
        (true, false, 1, None),
        (true, false, 0, Some(eml_core::ErrorCode::ReadFailed)),
        (true, false, 0, Some(eml_core::ErrorCode::OutputOverlap)),
    ] {
        assert!(!results_cover_inventory(
            complete,
            interrupted,
            remaining,
            error
        ));
    }
}

#[test]
fn represented_preexecution_failures_count_without_inventing_outcomes() {
    let totals =
        BatchTotals::from([(None, Removals::default()); 2], 0).with_unclassified_failures(2);
    assert_eq!(totals.emails, 2);
    assert_eq!(totals.problems(), 2);
    assert!(totals.counts.is_empty());
    assert_eq!(
        totals
            .headline(HeadlineMode::Done {
                incomplete_create: false
            })
            .parts,
        ["2 can’t be copied"]
    );
    assert!(Severity::Failure.is_problem());
    assert!(Severity::Attention.is_problem());
    assert!(!Severity::Pending.is_problem());
    assert!(!Severity::Neutral.is_problem());
}

fn assert_headline(outcomes: &[Outcome], mode: HeadlineMode, verdict: &str, parts: &[&str]) {
    let totals = BatchTotals::from(
        outcomes.iter().map(|o| {
            (
                Some(*o),
                Removals {
                    attachments: 1,
                    other: 0,
                    bytes: 100,
                },
            )
        }),
        0,
    );
    let headline = totals.headline(mode);
    assert_eq!(headline.verdict, verdict);
    assert_eq!(headline.parts, parts);
    assert!(headline.parts.iter().all(|p| !p.starts_with("0 ")));
}
#[test]
fn headline_check_removals() {
    assert_headline(
        &[Outcome::Ready],
        HeadlineMode::Check { total: Some(1) },
        "1 email",
        &["1 ready", "1 attachment", "100 B would be removed"],
    );
}
#[test]
fn headline_lists_other_removals_without_attachments() {
    let totals = BatchTotals::from(
        [(
            Some(Outcome::Ready),
            Removals {
                attachments: 0,
                other: 2,
                bytes: 100,
            },
        )],
        0,
    );
    assert_eq!(
        totals
            .headline(HeadlineMode::Check { total: Some(1) })
            .parts,
        ["1 ready", "2 other removals", "100 B would be removed"]
    );
}
#[test]
fn headline_check_plain_and_existing() {
    assert_headline(
        &[Outcome::NothingToRemove, Outcome::WillVerify],
        HeadlineMode::Check { total: Some(2) },
        "2 emails",
        &["1 with no attachments", "1 copy to verify"],
    );
}
#[test]
fn headline_check_unknown_inventory() {
    assert_headline(
        &[],
        HeadlineMode::Check { total: None },
        "Emails not checked",
        &[],
    );
}
#[test]
fn headline_done_counts_copied_as_is_in_verdict() {
    assert_headline(
        &[
            Outcome::CopySaved,
            Outcome::CopiedAsIs,
            Outcome::AlreadyExists,
            Outcome::Failed(eml_core::ErrorCode::Malformed),
        ],
        HeadlineMode::Done {
            incomplete_create: false,
        },
        "Finished",
        &[
            "1 copy saved",
            "1 copied as is",
            "1 already existed",
            "1 attachment",
            "100 B removed",
            "1 can’t be copied",
        ],
    );
}
#[test]
fn headline_done_attention() {
    assert_headline(
        &[Outcome::NeedsChecking],
        HeadlineMode::Done {
            incomplete_create: false,
        },
        "Finished",
        &["1 saved, needs checking"],
    );
}
#[test]
fn headline_done_incomplete() {
    assert_headline(
        &[],
        HeadlineMode::Done {
            incomplete_create: true,
        },
        "Processing incomplete",
        &[],
    );
}
#[test]
fn headline_done_failure() {
    assert_headline(
        &[Outcome::Failed(eml_core::ErrorCode::Malformed)],
        HeadlineMode::Done {
            incomplete_create: false,
        },
        "No copies saved",
        &["1 can’t be copied"],
    );
}
#[test]
fn headline_done_all_existing() {
    for (count, part) in [(1, "1 already existed"), (40, "40 already existed")] {
        assert_headline(
            &vec![Outcome::AlreadyExists; count],
            HeadlineMode::Done {
                incomplete_create: false,
            },
            "Finished",
            &[part],
        );
    }
}
#[test]
fn headline_stopped_omits_zero_counts() {
    assert_headline(
        &[
            Outcome::CopySaved,
            Outcome::CopiedAsIs,
            Outcome::NotProcessed,
        ],
        HeadlineMode::Stopped,
        "Stopped",
        &[
            "1 copy saved",
            "1 copied as is",
            "1 attachment",
            "100 B removed",
            "1 not processed",
        ],
    );
    assert_headline(
        &[Outcome::NotProcessed],
        HeadlineMode::Stopped,
        "Stopped",
        &["1 not processed"],
    );
    assert_headline(&[], HeadlineMode::Stopped, "Stopped", &[]);
}

#[test]
fn plain_failure_has_no_redundant_no_publication() {
    let mut f = facts();
    f.result = ResultKind::Failed;
    f.publication = Publication::NotPublished;
    f.error = Some(eml_core::ErrorCode::Malformed);
    f.cleanup.state = CleanupState::NotNeeded;
    assert!(
        !classify(&f)
            .consequences
            .contains(&Consequence::NoPublication)
    );
}

#[test]
fn existing_headline_does_not_repeat_its_count() {
    let totals = BatchTotals::from([(Some(Outcome::AlreadyExists), Removals::default()); 2], 0);
    let h = totals.headline(HeadlineMode::Done {
        incomplete_create: false,
    });
    assert_eq!(h.verdict, "Finished");
    assert_eq!(h.parts, ["2 already existed"]);
}

#[test]
fn headlines_count_failures_and_keep_existing_success() {
    for existing in [false, true] {
        let good = if existing {
            Outcome::AlreadyExists
        } else {
            Outcome::CopySaved
        };
        let items = std::iter::repeat_n(
            (
                Some(good),
                Removals {
                    attachments: 1,
                    other: 0,
                    bytes: 50,
                },
            ),
            17,
        )
        .chain(std::iter::repeat_n(
            (
                Some(Outcome::Failed(eml_core::ErrorCode::Malformed)),
                Removals::default(),
            ),
            6,
        ));
        let totals = BatchTotals::from(items, 0);
        let h = totals.headline(HeadlineMode::Done {
            incomplete_create: false,
        });
        assert!(
            h.parts.iter().any(|p| p == "6 can’t be copied"),
            "{:?}",
            h.parts
        );
        assert_eq!(h.verdict, "Finished");
        assert!(h.parts.iter().any(|part| part
            == if existing {
                "17 already existed"
            } else {
                "17 copies saved"
            }));
        assert!(
            totals
                .headline(HeadlineMode::Check { total: Some(23) })
                .parts
                .iter()
                .any(|p| p == "6 can’t be copied")
        );
    }
}

#[test]
fn an_outcome_never_confirms_a_plan_with_contradictory_evidence() {
    let mut planned = facts();
    planned.result = ResultKind::Planned;
    planned.plan = Some(PlanAction::Create);
    planned.publication = Publication::NotPublished;
    planned.address = AddressState::NotChecked;
    planned.candidate_identity_known = false;
    planned.final_readback = None;
    planned.file_sync = None;
    let no_sync = NamespaceObservation {
        receipt: None,
        required_edges: 0,
        completed_edges: 0,
        failed_edge_index: None,
    };
    planned.namespace_sync = no_sync;
    planned.cleanup.state = CleanupState::NotNeeded;
    assert_eq!(classify(&planned).kind, MeaningKind::Prepared);

    type Change = (&'static str, fn(&mut OutcomeFacts));
    let changes: [Change; 6] = [
        ("prior publication", |f| {
            f.publication = Publication::Published
        }),
        ("recorded failure", |f| {
            f.error = Some(eml_core::ErrorCode::WriteFailed)
        }),
        ("unresolved cleanup", |f| {
            f.cleanup.state = CleanupState::Unknown
        }),
        ("file sync recorded", |f| f.file_sync = facts().file_sync),
        ("namespace work recorded", |f| {
            f.namespace_sync = facts().namespace_sync
        }),
        ("existing-copy facts on a Create plan", |f| {
            f.existing = Some(ExistingFacts {
                identity_known: true,
                bytes_equal: Some(true),
                stable: true,
                address: AddressState::NotChecked,
                file_sync: None,
                namespace_sync: f.namespace_sync,
            })
        }),
    ];
    for (name, change) in changes {
        let mut contradictory = planned.clone();
        change(&mut contradictory);
        let meaning = classify(&contradictory);
        assert_eq!(meaning.kind, MeaningKind::Unestablished, "{name}");
        assert_eq!(meaning.removal_mode, RemovalMode::Selected, "{name}");
    }

    let mut failure = planned;
    failure.result = ResultKind::Failed;
    failure.error = Some(eml_core::ErrorCode::WriteFailed);
    assert_eq!(classify(&failure).kind, MeaningKind::Unestablished);
    failure.plan = None;
    assert_eq!(classify(&failure).kind, MeaningKind::NotPublished);
}

#[test]
fn failure_wording_preserves_the_specific_cause() {
    use eml_core::ErrorCode::*;
    for (code, label, guidance) in [
        (MailboxFile, "Several emails in a file", "mailbox export"),
        (NoBody, "No text to keep", "no plain-text or HTML body"),
        (Protected, "Protected content", "signed or encrypted"),
        (
            UnsupportedMime,
            "Unsupported format",
            "unsupported structure",
        ),
        (LimitExceeded, "Too large or complex", "deeply nested"),
        (SourceNotRegular, "Not a file", "isn’t a regular file"),
        (
            SourceChanged,
            "Changed while reading",
            "changed while it was being read",
        ),
        (
            DestinationExists,
            "Name already taken",
            "already uses the copy’s name",
        ),
        (
            DestinationCollision,
            "Duplicate copy name",
            "Another email in this batch would get the same copy name",
        ),
        (
            SourceDestinationAlias,
            "Would overwrite original",
            "replace an original",
        ),
        (
            DestinationUnsupported,
            "Folder not supported",
            "doesn’t support no-overwrite renames",
        ),
        (
            StageFailed,
            "Couldn’t save copy",
            "free space and permissions",
        ),
        (
            WriteFailed,
            "Couldn’t save copy",
            "free space and permissions",
        ),
        (Internal, "Couldn’t copy", "internal check failed"),
    ] {
        let outcome = Outcome::Failed(code);
        assert_eq!(outcome.label(), label, "{code}");
        assert_eq!(RunFailure(code).label(), label, "{code}");
        assert!(outcome.explanation().contains(guidance), "{code}");
    }
    for (code, guidance) in [
        (InputLimitExceeded, "selected paths are too long"),
        (OutputOverlap, "Use a save folder outside"),
        (InputAdmissionFailed, "Check that they still exist"),
        (OutputFailed, "Results could not be reported"),
    ] {
        assert!(RunFailure(code).explanation().contains(guidance), "{code}");
    }
}

#[test]
fn summary_nouns_and_action_labels_preserve_counts_and_cleanup_state() {
    assert_eq!(Outcome::Unknown.count_label(2), "2 results unknown");
    assert_eq!(
        Outcome::NeedsChecking.count_label(2),
        "2 saved, need checking"
    );
    assert_eq!(
        skipped_summary(eml_core::SkippedEntries {
            hidden: 2,
            link: 1,
            generated_copy: 3,
            other_extension: 4
        })
        .unwrap(),
        "Skipped 10: 2 hidden, 1 link, 3 existing copies, 4 not .eml"
    );
    assert_eq!(Outcome::CopySaved.count_label(1), "1 copy saved");
    assert_eq!(Outcome::CopySaved.count_label(2), "2 copies saved");
    assert_eq!(Outcome::WillVerify.count_label(1), "1 copy to verify");
    assert_eq!(Outcome::WillVerify.count_label(2), "2 copies to verify");
    assert_eq!(remove_attachments_label(), "Remove Attachments");
    assert_eq!(emails_to_copy(2), "2 emails will be copied");
    for (state, label) in [
        (CleanupState::NotNeeded, "Not needed"),
        (CleanupState::Complete, "Complete"),
        (CleanupState::Residual, "Residual"),
        (CleanupState::Unknown, "Unknown"),
    ] {
        assert_eq!(cleanup_label(state), label);
    }
}

#[test]
fn request_field_diagnostics_only_keep_short_safe_names() {
    let safe = "x".repeat(48);
    for (reason, wording) in [
        (RequestDocumentReason::unknown_field(&safe), "unknown field"),
        (
            RequestDocumentReason::duplicate_field(&safe),
            "duplicate field",
        ),
    ] {
        assert!(request_document_error(2, 3, &reason).contains(&format!("{wording} `{safe}`")));
    }
    for invalid in ["x".repeat(49), "a\nb".to_owned()] {
        for (reason, wording) in [
            (
                RequestDocumentReason::unknown_field(&invalid),
                "unknown field",
            ),
            (
                RequestDocumentReason::duplicate_field(&invalid),
                "duplicate field",
            ),
        ] {
            assert!(
                request_document_error(2, 3, &reason)
                    .contains(&format!("{wording} (name omitted)"))
            );
        }
    }
}

fn typography_issue(message: &str, core: bool) -> Option<&'static str> {
    if message.as_bytes().windows(3).any(|window| {
        window[0].is_ascii_alphabetic() && window[1] == b'\'' && window[2].is_ascii_alphabetic()
    }) {
        return Some("ASCII apostrophe");
    }
    if message.contains("...") {
        return Some("ASCII ellipsis");
    }
    let lower = message.to_ascii_lowercase();
    if core
        && (lower.contains("technical details")
            || lower
                .split(|ch: char| !ch.is_ascii_alphabetic())
                .any(|word| matches!(word, "added" | "drop" | "picker" | "click")))
    {
        return Some("interface-specific wording");
    }
    None
}

#[test]
fn message_sources_use_shared_typography_and_core_wording_is_interface_neutral() {
    for (source, core) in [
        (include_str!("../src/vocabulary.rs"), true),
        (include_str!("../../eml-gui/src/wording.rs"), false),
    ] {
        for message in source.split('"').skip(1).step_by(2) {
            assert_eq!(typography_issue(message, core), None, "{message}");
        }
    }
}

#[test]
fn wording_check_rejects_the_defects_it_guards() {
    for (bad, expected) in [
        ("It isn't ready.", "ASCII apostrophe"),
        ("Waiting...", "ASCII ellipsis"),
        ("The added emails are ready.", "interface-specific wording"),
        ("Drop the emails.", "interface-specific wording"),
        ("Open the folder picker.", "interface-specific wording"),
        ("Click the item.", "interface-specific wording"),
        ("Open the technical details.", "interface-specific wording"),
    ] {
        assert_eq!(typography_issue(bad, true), Some(expected), "{bad}");
    }
    assert_eq!(typography_issue("The copy isn’t ready…", true), None);
    assert_eq!(typography_issue("Choose a folder.", false), None);
}

fn contains_sentence_literal(source: &str) -> bool {
    source
        .split('"')
        .skip(1)
        .step_by(2)
        .any(|literal| literal.contains(' ') && literal.ends_with('.'))
}

#[test]
fn operation_detail_sources_use_unpunctuated_fragments() {
    for source in [
        include_str!("../src/binding.rs"),
        include_str!("../src/collection.rs"),
        include_str!("../src/collection/traversal.rs"),
        include_str!("../src/destination.rs"),
        include_str!("../src/failure.rs"),
        include_str!("../src/request.rs"),
        include_str!("../src/run.rs"),
        include_str!("../src/run/existing.rs"),
        include_str!("../src/run/publication.rs"),
        include_str!("../src/source.rs"),
        include_str!("../../eml-message/src/message/parse.rs"),
        include_str!("../../eml-message/src/plan.rs"),
        include_str!("../../eml-message/src/verify.rs"),
    ] {
        let production = source.split("#[cfg(test)]").next().unwrap();
        assert!(!contains_sentence_literal(production));
    }
    assert!(contains_sentence_literal(
        r#"check("Folder cannot be inspected.")"#
    ));
}
#[test]
fn failure_and_request_admission_delegate_sentence_wording() {
    for source in [
        include_str!("../src/failure.rs"),
        include_str!("../src/request.rs"),
    ] {
        assert!(!contains_sentence_literal(
            source.split("#[cfg(test)]").next().unwrap()
        ));
    }
    assert!(contains_sentence_literal(
        r#"f.write_str("The input is missing.")"#
    ));
}

#[test]
fn headline_keeps_grouped_failures_separate_from_attention_outcomes() {
    use eml_core::ErrorCode;
    let outcomes = std::iter::repeat_n(Outcome::Failed(ErrorCode::BindFailed), 999).chain([
        Outcome::Failed(ErrorCode::Malformed),
        Outcome::NeedsChecking,
        Outcome::Unknown,
    ]);
    let totals = BatchTotals::from(
        outcomes.map(|outcome| (Some(outcome), Removals::default())),
        0,
    );
    assert_eq!(
        totals
            .headline(HeadlineMode::Done {
                incomplete_create: false
            })
            .parts,
        [
            "1 saved, needs checking",
            "1 result unknown",
            "1,000 can’t be copied"
        ]
    );
}

#[test]
fn headline_outcome_counts_partition_the_inventory() {
    use eml_core::ErrorCode;
    let outcomes = [
        Outcome::Ready,
        Outcome::NothingToRemove,
        Outcome::CopySaved,
        Outcome::CopiedAsIs,
        Outcome::AlreadyExists,
        Outcome::WillVerify,
        Outcome::NeedsChecking,
        Outcome::Unknown,
        Outcome::Failed(ErrorCode::BindFailed),
        Outcome::Failed(ErrorCode::Malformed),
    ];
    // Fixed seed for repeatability. Take high bits so counts vary independently
    // of the low-bit cycle of the generator.
    let mut seed = 41_u64;
    for _ in 0..128 {
        let counts = outcomes.map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 61) as usize
        });
        let remaining = (seed >> 58 & 7) as usize;
        let settled: usize = counts.iter().sum();
        let items = outcomes
            .into_iter()
            .zip(counts)
            .flat_map(|(outcome, count)| {
                std::iter::repeat_n((Some(outcome), Removals::default()), count)
            });
        let totals = BatchTotals::from(items, remaining);
        let headline = totals.headline(HeadlineMode::Stopped);
        let mut represented = 0;
        for part in headline.parts {
            let count: usize = part.split_once(' ').unwrap().0.parse().unwrap();
            if part.ends_with(" not processed") {
                assert_eq!(count, remaining);
            } else {
                represented += count;
            }
        }
        assert_eq!(represented, settled);
    }
}

#[test]
fn spoken_status_clauses_omit_visual_punctuation() {
    use eml_core::ErrorCode;
    let outcomes = [
        Outcome::Ready,
        Outcome::NothingToRemove,
        Outcome::CopySaved,
        Outcome::CopiedAsIs,
        Outcome::AlreadyExists,
        Outcome::WillVerify,
        Outcome::NeedsChecking,
        Outcome::Unknown,
        Outcome::NotProcessed,
    ];
    for outcome in outcomes
        .into_iter()
        .chain(ErrorCode::ALL.iter().copied().map(Outcome::Failed))
    {
        let status = outcome.spoken_status(None);
        assert!(!status.contains('…'), "{outcome:?}: {status}");
        assert!(!status.contains(", "), "{outcome:?}: {status}");
    }
}
