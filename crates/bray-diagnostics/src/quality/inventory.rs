// rust-style: allow(module-too-large, reason = "the exhaustive diagnostic-kind-to-contract table stays together so additions remain compiler-enforced")

use super::contract::{DiagnosticComponentContract, DiagnosticQualityContract};
use crate::{
    DiagnosticArgName, DiagnosticKind, DiagnosticNoteKind, DiagnosticRelatedLocationKind,
    DiagnosticSuggestionApplicability, DiagnosticSuggestionKind,
};

macro_rules! primary_components {
    ($args:expr) => {
        &[DiagnosticComponentContract::PrimaryMessage { args: $args }]
    };
}

macro_rules! note_components {
    ($primary_args:expr, [$($kind:expr),+ $(,)?]) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::Note { kinds: &[$($kind),+], args: &[] },
        ]
    };
    ($primary_args:expr, $kind:expr) => {
        note_components!($primary_args, [$kind])
    };
}

macro_rules! related_components {
    ($primary_args:expr, $kind:expr) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::RelatedLocation { kind: $kind, args: &[] },
        ]
    };
}

macro_rules! related_note_components {
    ($primary_args:expr, $related_kind:expr, [$($note_kind:expr),+ $(,)?]) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::RelatedLocation { kind: $related_kind, args: &[] },
            DiagnosticComponentContract::Note { kinds: &[$($note_kind),+], args: &[] },
        ]
    };
    ($primary_args:expr, $related_kind:expr, $note_kind:expr) => {
        related_note_components!($primary_args, $related_kind, [$note_kind])
    };
}

macro_rules! note_suggestion_components {
    ($primary_args:expr, $note_kind:expr, $suggestion_kind:expr, $applicability:ident) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::Note { kinds: &[$note_kind], args: &[] },
            DiagnosticComponentContract::Suggestion {
                kind: $suggestion_kind,
                applicability: DiagnosticSuggestionApplicability::$applicability,
                args: &[],
            },
        ]
    };
}

macro_rules! interface_components {
    ($primary_args:expr) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::Note {
                kinds: &[DiagnosticNoteKind::InterfaceDependencyContext],
                args: &[
                    DiagnosticArgName::ExpectedPackageIdentity,
                    DiagnosticArgName::ExpectedProductIdentity,
                    DiagnosticArgName::ArtifactPath,
                ],
            },
        ]
    };
}

macro_rules! link_plan_components {
    ($primary_args:expr) => {
        &[
            DiagnosticComponentContract::PrimaryMessage { args: $primary_args },
            DiagnosticComponentContract::Note {
                kinds: &[DiagnosticNoteKind::LinkPlanContext],
                args: &[
                    DiagnosticArgName::ActualProductIdentity,
                    DiagnosticArgName::TargetTriple,
                    DiagnosticArgName::LinkerDriverIdentity,
                ],
            },
        ]
    };
}

impl DiagnosticKind {
    /// Returns this category's exhaustive goal-state quality contract.
    // rust-style: allow(function-too-large, reason = "all diagnostic quality contracts form one exhaustive protocol inventory")
    pub const fn quality_contract(self) -> DiagnosticQualityContract {
        use DiagnosticArgName::{
            ActualArtifactDigest, ActualByteCount, ActualCount, ActualPackageIdentity, ActualProductIdentity,
            ActualProductKind, ActualRevision, ActualRuntimeAbi, ActualSyntaxKind, ActualTargetIdentity,
            ActualTargetPredicateValueKind, ActualTargetTriple, ActualTargetValue, ActualType, AlignmentKind,
            ArrayGeneratorCardinalityProblem, ArtifactKind, ArtifactOrdinal, ArtifactPath, ByteCount, CallableAbi,
            CallableOverloadProblem, CallbackStateProblem, CodegenBackendIdentity, CodegenBackendReport,
            ConflictingType, ConstantOperation, ContractObligation, CopyContractProblem, DeclarationName,
            DocumentColumn, DocumentLine, DocumentParseKind, EmissionFailure, ExpectedArtifactDigest,
            ExpectedByteCount, ExpectedCount, ExpectedNameKind, ExpectedPackageIdentity, ExpectedProductIdentity,
            ExpectedRevision, ExpectedRuntimeAbi, ExpectedSyntaxKind, ExpectedTargetIdentity,
            ExpectedTargetPredicateValueKind, ExpectedTargetTriple, ExpectedTargetValue, ExpectedType,
            ExpressionCategory, ExternalToolExit, ExternalToolFailureKind, ExternalToolOperation, FilePath,
            FirstValueType, ImplementationOverloadProblem, InputIndex, InputNames, InterfaceLimit,
            InterfaceRecordIndex, InterfaceSemanticProblem, InterfaceSymbolGraphProblem, InterfaceSymbolIdentity,
            InterfaceValidationFailure, IoErrorKind, LayoutProblem, LinkOptimizationReportProblem, LinkRequirement,
            LinkerDriverIdentity, MaximumAlignment, MaximumCount, MemoryOperation, NativeLinkDirectiveProblem,
            NativeProductFailureKind, NativeSymbolDirectiveProblem, PatternCoverage, PatternUnreachability,
            PlatformServiceSignatureProblem, ProjectCommandFailure, ProjectDependencyCycleMember, ProjectManifestField,
            ProjectPath, ProjectSelectionProblem, PropagationProblem, ReferencedName, RequiredAlignment,
            RuntimeArtifactProblem, SelectionCandidates, SelectionKind, SelectionRejections, SourceCount, SourceInput,
            StandardLibraryManifestProblem, StorageAccess, StoredTypeProblem, TargetControlProblem,
            TargetControlRequirement, TargetDependency, TargetRepresentation, TargetTriple, TextOffset, TokenText,
            TraitFulfillmentMismatch, TraitMemberName, UnavailableCpu, UnionTagProblem, UnsupportedEmissionReason,
            WorkerCount,
        };

        use DiagnosticNoteKind::{
            BlockCommentNeedsTerminator, BomOnlyAllowedAtStart, CharacterLiteralMustContainOneScalar,
            CharacterLiteralNeedsTerminator, CharacterNotAccepted, EscapeMustBeKnown, EscapeTemplateBraces,
            FollowMultilineStringLayout, IdentifierSpellingMustBeValid, IdentifiersMustBeAscii,
            LineBreaksMustBeLfOrCrlf, OnlyImaginaryNumericSuffix, PackageIdentityMustBeValid,
            PackageVersionMustBeValid, RuntimeArtifactMustBeUsable, SeparateStarFromTargetSelection,
            SourceFileMustBeReadable, SourceIdsAreCompact, SourceInputNeedsStableIdentity, SourceInputRequired,
            SourceMustBeUtf8, SourceMustMatchFormatterOutput, SourceTextOffsetsAreCompact,
            StringLiteralNeedsTerminator, UnicodeEscapeMustBeScalar, WorkerBudgetMustBePositive,
        };

        match self {
            Self::CheckingPredicateBlockNotAllowed => Self::quality_source(
                &[ActualSyntaxKind],
                note_components!(&[ActualSyntaxKind], DiagnosticNoteKind::PredicateControlFlowRequiresConstHelper),
            ),
            Self::CheckingContractAssertionMessageNotLiteral => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingContractConditionNotPortable => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::StatePortableCondition))
            }
            Self::CheckingContractAssertionUnderTotal => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::RemoveAssertionUnderTotal))
            }
            Self::CheckingWriteSetExceeded => Self::quality_source(
                &[],
                note_components!(
                    &[],
                    [
                        DiagnosticNoteKind::NameChangedStorage,
                        DiagnosticNoteKind::AllowUnlimitedCode
                    ]
                ),
            ),
            Self::CheckingConstantWritesOutside => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::RemoveOutsideWrite))
            }
            Self::CheckingContractAssertionNotCheckable => Self::quality_source(
                &[DiagnosticArgName::UncheckableCondition],
                note_components!(
                    &[DiagnosticArgName::UncheckableCondition],
                    DiagnosticNoteKind::RemoveUncheckableAssertion
                ),
            ),
            Self::CheckingPostconditionChangedOwnedInput => Self::quality_source(
                &[
                    DiagnosticArgName::ReferencedName,
                    DiagnosticArgName::OwnedInputChange,
                ],
                note_components!(
                    &[
                        DiagnosticArgName::ReferencedName,
                        DiagnosticArgName::OwnedInputChange
                    ],
                    DiagnosticNoteKind::BorrowMentionedInput
                ),
            ),
            Self::CheckingPostconditionNotProven => Self::quality_source(
                &[DiagnosticArgName::ExecutionProofFailure],
                note_components!(
                    &[],
                    [
                        DiagnosticNoteKind::EstablishPostcondition,
                        DiagnosticNoteKind::StorageEvidenceRequired,
                        DiagnosticNoteKind::PromiseWhatTraitPromises,
                    ]
                ),
            ),
            Self::SourceFileReadFailed => Self::quality_external(
                &[SourceInput, IoErrorKind],
                note_components!(&[SourceInput, IoErrorKind], SourceFileMustBeReadable),
            ),
            Self::SourceInvalidUtf8 => Self::quality_external(
                &[SourceInput, TextOffset],
                note_components!(&[SourceInput, TextOffset], SourceMustBeUtf8),
            ),
            Self::SourceTooManyInputs => Self::quality_external(
                &[SourceInput, SourceCount],
                note_components!(&[SourceInput, SourceCount], SourceIdsAreCompact),
            ),
            Self::SourceTextTooLarge => Self::quality_external(
                &[SourceInput, ByteCount],
                note_components!(&[SourceInput, ByteCount], SourceTextOffsetsAreCompact),
            ),
            Self::RequestMissingSourceInput => {
                Self::quality_invocation(&[SourceCount], note_components!(&[SourceCount], SourceInputRequired))
            }
            Self::RequestInvalidSourceInput => {
                Self::quality_external(&[SourceInput], note_components!(&[SourceInput], SourceInputNeedsStableIdentity))
            }
            Self::RequestReservedPackageIdentity | Self::RequestStandardLibraryPackageIdentityRequired => {
                Self::quality_external(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::RequestDuplicateSourceInput => {
                Self::quality_external(&[SourceInput], primary_components!(&[SourceInput]))
            }
            Self::RequestInvalidWorkerBudget => {
                Self::quality_external(&[WorkerCount], note_components!(&[WorkerCount], WorkerBudgetMustBePositive))
            }
            Self::RequestUnsupportedProductEmission => Self::quality_invocation(
                &[TargetTriple, UnsupportedEmissionReason],
                primary_components!(&[TargetTriple, UnsupportedEmissionReason]),
            ),
            Self::RuntimeArtifactMetadataReadFailed => Self::quality_artifact(
                &[ArtifactPath, IoErrorKind],
                note_components!(&[ArtifactPath, IoErrorKind], RuntimeArtifactMustBeUsable),
            ),
            Self::RuntimeArtifactMetadataInvalid => Self::quality_artifact(
                &[ArtifactPath, RuntimeArtifactProblem],
                note_components!(&[ArtifactPath, RuntimeArtifactProblem], RuntimeArtifactMustBeUsable),
            ),
            Self::RuntimeArtifactTargetMismatch => Self::quality_artifact(
                &[ArtifactPath, ExpectedTargetIdentity, ActualTargetIdentity],
                note_components!(
                    &[ArtifactPath, ExpectedTargetIdentity, ActualTargetIdentity,],
                    RuntimeArtifactMustBeUsable
                ),
            ),
            Self::RuntimeArtifactAbiMismatch => Self::quality_artifact(
                &[ArtifactPath, ExpectedRuntimeAbi, ActualRuntimeAbi],
                note_components!(
                    &[ArtifactPath, ExpectedRuntimeAbi, ActualRuntimeAbi],
                    RuntimeArtifactMustBeUsable
                ),
            ),
            Self::PackageArtifactReadFailed => {
                Self::quality_artifact(&[FilePath, IoErrorKind], interface_components!(&[FilePath, IoErrorKind]))
            }
            Self::PackageArtifactWriteFailed => Self::quality_artifact(
                &[ArtifactKind, FilePath, IoErrorKind],
                primary_components!(&[ArtifactKind, FilePath, IoErrorKind]),
            ),
            Self::StandardLibraryManifestInvalid => Self::quality_artifact(
                &[FilePath, StandardLibraryManifestProblem],
                interface_components!(&[FilePath, StandardLibraryManifestProblem]),
            ),
            Self::StandardLibraryArtifactLengthMismatch => Self::quality_artifact(
                &[FilePath, ExpectedByteCount, ActualByteCount],
                interface_components!(&[FilePath, ExpectedByteCount, ActualByteCount]),
            ),
            Self::StandardLibraryArtifactDigestMismatch => Self::quality_artifact(
                &[FilePath, ExpectedArtifactDigest, ActualArtifactDigest],
                interface_components!(&[FilePath, ExpectedArtifactDigest, ActualArtifactDigest]),
            ),
            Self::StandardLibraryTargetUnavailable => {
                Self::quality_artifact(&[TargetTriple], interface_components!(&[TargetTriple]))
            }
            Self::StandardLibraryRuntimeAbiMismatch => Self::quality_artifact(
                &[TargetTriple, ExpectedRuntimeAbi, ActualRuntimeAbi],
                interface_components!(&[TargetTriple, ExpectedRuntimeAbi, ActualRuntimeAbi]),
            ),
            Self::ToolchainSignatureReadFailed => Self::quality_artifact(
                &[FilePath, IoErrorKind],
                note_components!(
                    &[FilePath, IoErrorKind],
                    [
                        DiagnosticNoteKind::ReinstallToolchain,
                        DiagnosticNoteKind::AcceptUnofficialToolchain
                    ]
                ),
            ),
            Self::ToolchainSignatureMissing | Self::ToolchainSignatureWrong => Self::quality_artifact(
                &[FilePath],
                note_components!(
                    &[FilePath],
                    [
                        DiagnosticNoteKind::ReinstallToolchain,
                        DiagnosticNoteKind::AcceptUnofficialToolchain
                    ]
                ),
            ),
            Self::UnofficialStandardLibraryNotAccepted => {
                Self::quality_external(&[], note_components!(&[], [DiagnosticNoteKind::AcceptUnofficialToolchain]))
            }
            Self::UnofficialToolchainAccepted => {
                Self::quality_external(&[], note_components!(&[], [DiagnosticNoteKind::UnofficialToolchainIsTrusted]))
            }
            Self::InspectionReportWriteFailed | Self::CompilerProfileWriteFailed => {
                Self::quality_external(&[ProjectCommandFailure], primary_components!(&[ProjectCommandFailure]))
            }
            Self::ProjectManifestReadFailed => {
                Self::quality_external(&[FilePath, IoErrorKind], primary_components!(&[FilePath, IoErrorKind]))
            }
            Self::ProjectManifestParseFailed => Self::quality_external(
                &[FilePath, DocumentParseKind, DocumentLine, DocumentColumn],
                primary_components!(&[FilePath, DocumentParseKind, DocumentLine, DocumentColumn]),
            ),
            Self::ProjectPackageVersionInvalid => Self::quality_external(
                &[FilePath, ProjectManifestField, ReferencedName],
                note_components!(&[FilePath, ProjectManifestField, ReferencedName], PackageVersionMustBeValid),
            ),
            Self::ProjectPackageVersionMissingWorkspace => Self::quality_external(
                &[FilePath, ProjectManifestField],
                note_components!(&[FilePath, ProjectManifestField], PackageVersionMustBeValid),
            ),
            Self::ProjectManifestUnsupportedFormat => Self::quality_external(
                &[
                    FilePath,
                    ProjectManifestField,
                    ActualRevision,
                    ExpectedRevision,
                ],
                primary_components!(&[
                    FilePath,
                    ProjectManifestField,
                    ActualRevision,
                    ExpectedRevision,
                ]),
            ),
            Self::ProjectManifestInvalidPath => Self::quality_external(
                &[FilePath, ProjectManifestField, ProjectPath],
                primary_components!(&[FilePath, ProjectManifestField, ProjectPath]),
            ),
            Self::ProjectManifestInvalidName => Self::quality_external(
                &[FilePath, ProjectManifestField, ReferencedName],
                primary_components!(&[FilePath, ProjectManifestField, ReferencedName]),
            ),
            Self::ProjectManifestMissingSelection | Self::ProjectManifestMissingRootPackage => Self::quality_external(
                &[FilePath, ProjectManifestField],
                primary_components!(&[FilePath, ProjectManifestField]),
            ),
            Self::ProjectManifestUndeclaredFeature | Self::ProjectManifestUnknownSourceRoot => Self::quality_external(
                &[FilePath, ProjectManifestField, ReferencedName],
                primary_components!(&[FilePath, ProjectManifestField, ReferencedName]),
            ),
            Self::ProjectManifestUnneededTrust => Self::quality_external(
                &[FilePath, ActualPackageIdentity],
                note_components!(
                    &[FilePath, ActualPackageIdentity],
                    [DiagnosticNoteKind::RemoveTrustedFromPackageEntry]
                ),
            ),
            Self::ProjectManifestUnknownTarget => Self::quality_external(
                &[FilePath, ProjectManifestField, TargetTriple],
                primary_components!(&[FilePath, ProjectManifestField, TargetTriple]),
            ),
            Self::ProjectManifestUnknownCpu => {
                Self::quality_external(&[FilePath, UnavailableCpu], primary_components!(&[FilePath, UnavailableCpu]))
            }
            Self::ProjectManifestUnexpectedTestedLibrary => Self::quality_external(
                &[FilePath, ProjectManifestField, ActualProductIdentity],
                primary_components!(&[FilePath, ProjectManifestField, ActualProductIdentity]),
            ),
            Self::ProjectSourceRootInvalid
            | Self::ProjectSourceRootContainsSymlink
            | Self::ProjectSourceRootContainsNonUtf8Path => Self::quality_external(
                &[FilePath, ProjectManifestField, ProjectPath],
                primary_components!(&[FilePath, ProjectManifestField, ProjectPath]),
            ),
            Self::ProjectSourceRootReadFailed | Self::ProjectWorkspacePackagePathReadFailed => Self::quality_external(
                &[FilePath, ProjectManifestField, ProjectPath, IoErrorKind],
                primary_components!(&[FilePath, ProjectManifestField, ProjectPath, IoErrorKind]),
            ),
            Self::ProjectDependencyProductUnknown | Self::ProjectDependencyProductNotLibrary => Self::quality_external(
                &[
                    FilePath,
                    ProjectManifestField,
                    ActualPackageIdentity,
                    ActualProductIdentity,
                ],
                primary_components!(&[
                    FilePath,
                    ProjectManifestField,
                    ActualPackageIdentity,
                    ActualProductIdentity,
                ]),
            ),
            Self::ProjectDependencyProductTargetUnavailable => Self::quality_external(
                &[
                    FilePath,
                    ProjectManifestField,
                    ActualPackageIdentity,
                    ActualProductIdentity,
                    TargetTriple,
                ],
                primary_components!(&[
                    FilePath,
                    ProjectManifestField,
                    ActualPackageIdentity,
                    ActualProductIdentity,
                    TargetTriple,
                ]),
            ),
            Self::ProjectManifestUnknownTargetPredicateProperty => Self::quality_external(
                &[FilePath, ProjectManifestField, ReferencedName],
                primary_components!(&[FilePath, ProjectManifestField, ReferencedName]),
            ),
            Self::ProjectManifestTargetPredicateValueKindMismatch => Self::quality_external(
                &[
                    FilePath,
                    ProjectManifestField,
                    ReferencedName,
                    ExpectedTargetPredicateValueKind,
                    ActualTargetPredicateValueKind,
                ],
                primary_components!(&[
                    FilePath,
                    ProjectManifestField,
                    ReferencedName,
                    ExpectedTargetPredicateValueKind,
                    ActualTargetPredicateValueKind,
                ]),
            ),
            Self::ProjectPackageIdentityReserved | Self::ProjectStandardLibraryPackageIdentityRequired => {
                Self::quality_external(
                    &[FilePath, ProjectManifestField, ActualPackageIdentity],
                    primary_components!(&[FilePath, ProjectManifestField, ActualPackageIdentity]),
                )
            }
            Self::ProjectStandardLibraryRootPackageRequired => Self::quality_external(
                &[FilePath, ProjectManifestField, ExpectedPackageIdentity],
                primary_components!(&[FilePath, ProjectManifestField, ExpectedPackageIdentity]),
            ),
            Self::ProjectManifestDuplicateSelection => Self::quality_external(
                &[FilePath, ProjectManifestField, ReferencedName],
                primary_components!(&[FilePath, ProjectManifestField, ReferencedName]),
            ),
            Self::ProjectDependencyPackageUnknown => Self::quality_external(
                &[FilePath, ProjectManifestField, ActualPackageIdentity],
                primary_components!(&[FilePath, ProjectManifestField, ActualPackageIdentity]),
            ),
            Self::ProjectDependencyCycle => Self::quality_external(
                &[FilePath, ProjectManifestField, ProjectDependencyCycleMember],
                primary_components!(&[FilePath, ProjectManifestField, ProjectDependencyCycleMember,]),
            ),
            Self::ProjectCommandSelectionInvalid => {
                Self::quality_external(&[ProjectSelectionProblem], primary_components!(&[ProjectSelectionProblem]))
            }
            Self::ProjectGeneratorFailed => Self::quality_external(
                &[
                    FilePath,
                    ReferencedName,
                    DiagnosticArgName::ProjectGeneratorFailure,
                ],
                primary_components!(&[
                    FilePath,
                    ReferencedName,
                    DiagnosticArgName::ProjectGeneratorFailure
                ]),
            ),
            Self::ProjectCommandFailed => {
                Self::quality_external(&[ProjectCommandFailure], primary_components!(&[ProjectCommandFailure]))
            }
            Self::ProjectInitializationIdentityInvalid => Self::quality_external(
                &[ReferencedName],
                note_components!(&[ReferencedName], PackageIdentityMustBeValid),
            ),
            Self::ProjectInitializationPathConflict => {
                Self::quality_external(&[FilePath], primary_components!(&[FilePath]))
            }
            Self::ProjectInitializationWriteFailed => {
                Self::quality_external(&[FilePath, IoErrorKind], primary_components!(&[FilePath, IoErrorKind]))
            }
            Self::FormatterSourceNotFormatted => Self::quality_external(
                &[FilePath],
                note_suggestion_components!(
                    &[FilePath],
                    SourceMustMatchFormatterOutput,
                    DiagnosticSuggestionKind::FormatSource,
                    Manual
                ),
            ),
            Self::FormatterSourceInvalidUtf8 | Self::FormatterSourceHasSyntaxErrors => {
                Self::quality_external(&[FilePath], primary_components!(&[FilePath]))
            }
            Self::FormatterConfigurationMalformed => Self::quality_external(
                &[FilePath, DocumentParseKind, DocumentLine, DocumentColumn],
                primary_components!(&[FilePath, DocumentParseKind, DocumentLine, DocumentColumn]),
            ),
            Self::FormatterSourceTooLarge => {
                Self::quality_external(&[FilePath, ByteCount], primary_components!(&[FilePath, ByteCount]))
            }
            Self::FormatterSourceWriteFailed | Self::FormatterConfigurationReadFailed => {
                Self::quality_external(&[FilePath, IoErrorKind], primary_components!(&[FilePath, IoErrorKind]))
            }
            Self::FormatterConfigurationUnknownRule => {
                Self::quality_external(&[FilePath, ReferencedName], primary_components!(&[FilePath, ReferencedName]))
            }
            Self::FormatterConfigurationInvalidMaximumWidth => {
                Self::quality_external(&[FilePath, ActualCount], primary_components!(&[FilePath, ActualCount]))
            }
            Self::LexicalInvalidCharacter => Self::quality_source(&[], note_components!(&[], CharacterNotAccepted)),
            Self::LexicalMisplacedBom => Self::quality_source(&[], note_components!(&[], BomOnlyAllowedAtStart)),
            Self::LexicalLoneCarriageReturn => Self::quality_source(
                &[],
                note_suggestion_components!(
                    &[],
                    LineBreaksMustBeLfOrCrlf,
                    DiagnosticSuggestionKind::ReplaceWithLineFeed,
                    MachineApplicable
                ),
            ),
            Self::LexicalNonAsciiIdentifier => Self::quality_source(&[], note_components!(&[], IdentifiersMustBeAscii)),
            Self::LexicalInvalidIdentifier => {
                Self::quality_source(&[TokenText], note_components!(&[TokenText], IdentifierSpellingMustBeValid))
            }
            Self::LexicalMalformedNumericLiteral => Self::quality_source(&[], primary_components!(&[])),
            Self::LexicalInvalidNumericSuffix => {
                Self::quality_source(&[TokenText], note_components!(&[TokenText], OnlyImaginaryNumericSuffix))
            }
            Self::LexicalMalformedCharacterLiteral => {
                Self::quality_source(&[], note_components!(&[], CharacterLiteralMustContainOneScalar))
            }
            Self::LexicalUnterminatedCharacterLiteral => Self::quality_source(
                &[],
                note_suggestion_components!(
                    &[],
                    CharacterLiteralNeedsTerminator,
                    DiagnosticSuggestionKind::AddTerminator,
                    MachineApplicable
                ),
            ),
            Self::LexicalUnterminatedStringLiteral => Self::quality_source(
                &[],
                note_suggestion_components!(
                    &[],
                    StringLiteralNeedsTerminator,
                    DiagnosticSuggestionKind::AddTerminator,
                    MachineApplicable
                ),
            ),
            Self::LexicalTextAfterOpeningQuotes
            | Self::LexicalTextBeforeClosingQuotes
            | Self::LexicalMissingStringIndentation => {
                Self::quality_source(&[], note_components!(&[], FollowMultilineStringLayout))
            }
            Self::LexicalUnescapedTemplateBrace => {
                Self::quality_source(&[], note_components!(&[], EscapeTemplateBraces))
            }
            Self::LexicalUnknownEscape => Self::quality_source(&[], note_components!(&[], EscapeMustBeKnown)),
            Self::LexicalInvalidUnicodeEscape => {
                Self::quality_source(&[TokenText], note_components!(&[TokenText], UnicodeEscapeMustBeScalar))
            }
            Self::LexicalStarAfterTargetSelection => {
                Self::quality_source(&[], note_components!(&[], SeparateStarFromTargetSelection))
            }
            Self::LexicalUnterminatedBlockComment => Self::quality_source(
                &[],
                note_suggestion_components!(
                    &[],
                    BlockCommentNeedsTerminator,
                    DiagnosticSuggestionKind::AddTerminator,
                    MachineApplicable
                ),
            ),
            Self::SyntaxExpectedToken => Self::quality_source(
                &[ExpectedSyntaxKind, ActualSyntaxKind],
                primary_components!(&[ExpectedSyntaxKind, ActualSyntaxKind]),
            ),
            Self::SyntaxUnexpectedToken => {
                Self::quality_source(&[ActualSyntaxKind], primary_components!(&[ActualSyntaxKind]))
            }
            Self::SyntaxUnexpectedEof => {
                Self::quality_source(&[ExpectedSyntaxKind], primary_components!(&[ExpectedSyntaxKind]))
            }
            Self::SyntaxExpectedExpression | Self::SyntaxNestingLimitExceeded => {
                Self::quality_source(&[], primary_components!(&[]))
            }
            Self::SyntaxInvalidDirectiveTarget => {
                Self::quality_source(&[DiagnosticArgName::DirectiveKind], primary_components!(&[]))
            }
            Self::SyntaxForeignForm => Self::quality_source(
                &[ReferencedName],
                note_components!(
                    &[ReferencedName],
                    [
                        DiagnosticNoteKind::BraySpelling,
                        DiagnosticNoteKind::WriteLet,
                        DiagnosticNoteKind::ReturnError,
                        DiagnosticNoteKind::EndWithScope,
                        DiagnosticNoteKind::LoopWithBreak,
                        DiagnosticNoteKind::LoopWhileNot,
                        DiagnosticNoteKind::MarkTrustedCall,
                        DiagnosticNoteKind::WriteListFromArray,
                        DiagnosticNoteKind::WriteElseIf,
                        DiagnosticNoteKind::WriteStepByOne,
                        DiagnosticNoteKind::WriteRangeBeforeEnd,
                        DiagnosticNoteKind::WriteConditionalValue,
                        DiagnosticNoteKind::WriteLambda,
                        DiagnosticNoteKind::WriteMatchArms,
                        DiagnosticNoteKind::WriteRangeLoop,
                        DiagnosticNoteKind::WriteLoopPattern,
                        DiagnosticNoteKind::WriteNameBeforeType,
                        DiagnosticNoteKind::UseSelfWithoutParameter,
                        DiagnosticNoteKind::CallWithoutExclamationMark,
                        DiagnosticNoteKind::UnwrapNullable,
                        DiagnosticNoteKind::ConstructWithoutNew,
                        DiagnosticNoteKind::GuardPatternRange,
                        DiagnosticNoteKind::WriteArrayType,
                        DiagnosticNoteKind::WriteTraitInParentheses,
                    ]
                ),
            ),
            Self::SyntaxUnknownDirective => {
                Self::quality_source(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::DeclarationDuplicateName => Self::quality_source(
                &[DeclarationName],
                related_components!(&[DeclarationName], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::DeclarationConflictingModuleVisibility | Self::DeclarationConflictingModuleTrust => {
                Self::quality_source(&[], related_components!(&[], DiagnosticRelatedLocationKind::FirstDeclaration))
            }
            Self::DeclarationTrustedOutsideTrustedModule => Self::quality_source(
                &[DeclarationName],
                related_note_components!(
                    &[DeclarationName],
                    DiagnosticRelatedLocationKind::OrdinaryModule,
                    [DiagnosticNoteKind::AddTrustedToModule]
                ),
            ),
            Self::DeclarationTrustedModuleWithoutTrusted => Self::quality_source(
                &[DeclarationName],
                note_components!(&[DeclarationName], [DiagnosticNoteKind::RemoveTrustedFromModule]),
            ),
            Self::DeclarationTrustedModuleNotAccepted => Self::quality_source(
                &[DeclarationName, ActualPackageIdentity],
                note_components!(
                    &[DeclarationName, ActualPackageIdentity],
                    [DiagnosticNoteKind::AcceptTrustedCode]
                ),
            ),
            Self::DeclarationInternalUseOutsideTrustedModule => Self::quality_source(
                &[DeclarationName, ReferencedName],
                related_note_components!(
                    &[DeclarationName, ReferencedName],
                    DiagnosticRelatedLocationKind::OrdinaryModule,
                    [DiagnosticNoteKind::AddTrustedForInternalUse]
                ),
            ),
            Self::DeclarationDuplicateLifecycleSlot => {
                Self::quality_source(&[], related_components!(&[], DiagnosticRelatedLocationKind::FirstDeclaration))
            }
            Self::DeclarationConditionalEnd => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::MoveConditionToType]))
            }
            Self::DeclarationDuplicateModifier
            | Self::DeclarationIncompatibleModifiers
            | Self::DeclarationInvalidModifier
            | Self::DeclarationBodyRequired
            | Self::DeclarationBodyNotAllowed
            | Self::DeclarationDuplicateDirective
            | Self::DeclarationIncompatibleDirectives
            | Self::DeclarationInvalidDirectiveTarget
            | Self::DeclarationInvalidParameterOrder
            | Self::DeclarationInvalidMemberPlacement => Self::quality_source(&[], primary_components!(&[])),
            Self::InterfaceInvalidMagic
            | Self::InterfaceUnsupportedFormatRevision
            | Self::InterfaceUnsupportedLanguageRevision
            | Self::InterfaceUnsupportedEncoding
            | Self::InterfaceValidationFailed
            | Self::InterfaceHashMismatch
            | Self::InterfaceSectionChecksumMismatch
            | Self::InterfaceResourceLimitExceeded => Self::quality_artifact(
                &[InterfaceValidationFailure],
                interface_components!(&[InterfaceValidationFailure]),
            ),
            Self::InterfacePackageIdentityMismatch => Self::quality_artifact(
                &[ExpectedPackageIdentity, ActualPackageIdentity],
                interface_components!(&[ExpectedPackageIdentity, ActualPackageIdentity]),
            ),
            Self::InterfaceProductIdentityMismatch => Self::quality_artifact(
                &[ExpectedProductIdentity, ActualProductIdentity],
                interface_components!(&[ExpectedProductIdentity, ActualProductIdentity]),
            ),
            Self::InterfaceConstantCallableBodyUnavailable | Self::InterfaceExecutableTemplateUnavailable => {
                Self::quality_artifact(&[], interface_components!(&[]))
            }
            Self::InterfaceSymbolCapacityExceeded => Self::quality_external(
                &[
                    ActualPackageIdentity,
                    InterfaceLimit,
                    ActualCount,
                    MaximumCount,
                ],
                primary_components!(&[
                    ActualPackageIdentity,
                    InterfaceLimit,
                    ActualCount,
                    MaximumCount,
                ]),
            ),
            Self::InterfaceSymbolGraphInvalid => Self::quality_artifact(
                &[InterfaceSymbolGraphProblem],
                interface_components!(&[InterfaceSymbolGraphProblem]),
            ),
            Self::InterfaceSemanticSymbolUnresolved
            | Self::InterfaceSemanticSymbolKindInvalid
            | Self::InterfaceSemanticValueGraphInvalid
            | Self::InterfaceSemanticValueInvalid => {
                Self::quality_artifact(&[InterfaceSemanticProblem], interface_components!(&[InterfaceSemanticProblem]))
            }
            Self::InterfaceDuplicatePackage => {
                Self::quality_artifact(&[ActualPackageIdentity], interface_components!(&[ActualPackageIdentity]))
            }
            Self::InterfaceSymbolReferenceInvalid | Self::InterfaceDependencyReferenceInvalid => {
                Self::quality_artifact(&[InterfaceRecordIndex], interface_components!(&[InterfaceRecordIndex]))
            }
            Self::InterfaceMissingDependency => {
                Self::quality_artifact(&[ExpectedPackageIdentity], interface_components!(&[ExpectedPackageIdentity]))
            }
            Self::InterfaceDependencyProductMismatch => Self::quality_artifact(
                &[ExpectedProductIdentity, ActualProductIdentity],
                interface_components!(&[ExpectedProductIdentity, ActualProductIdentity]),
            ),
            Self::InterfaceDependencyContentMismatch => Self::quality_artifact(
                &[ExpectedArtifactDigest, ActualArtifactDigest],
                interface_components!(&[ExpectedArtifactDigest, ActualArtifactDigest]),
            ),
            Self::InterfaceDependencySymbolMissing => Self::quality_artifact(
                &[ExpectedPackageIdentity, InterfaceSymbolIdentity],
                interface_components!(&[ExpectedPackageIdentity, InterfaceSymbolIdentity]),
            ),
            Self::InterfaceCompilerDeclarationExported => {
                Self::quality_artifact(&[InterfaceSymbolIdentity], interface_components!(&[InterfaceSymbolIdentity]))
            }
            Self::BindingInterfaceTargetMismatch => Self::quality_artifact(
                &[
                    DeclarationName,
                    TargetDependency,
                    ExpectedTargetValue,
                    ActualTargetValue,
                ],
                primary_components!(&[
                    DeclarationName,
                    TargetDependency,
                    ExpectedTargetValue,
                    ActualTargetValue
                ]),
            ),
            Self::BindingUnusedUsing => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::RemoveUnusedUsing),
            ),
            Self::CheckingUnreadStore => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::RemoveUnreadStore))
            }
            Self::BindingUnreadVariable => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::DiscardUnreadVariable),
            ),
            Self::BindingUnresolvedName
            | Self::BindingUndeclaredDependency
            | Self::BindingAmbiguousName
            | Self::BindingInaccessibleName
            | Self::BindingCyclicModuleExport
            | Self::BindingCyclicTypeDefinition
            | Self::BindingInvalidModuleExportTarget => {
                Self::quality_source(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::BindingRuntimeValueInConstant => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::ConstantReadsOnlyConstants),
            ),
            Self::BindingEnclosingValueInLambda => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::PassValueToLambda),
            ),
            Self::BindingNameAlreadyDefined => Self::quality_source(
                &[ReferencedName],
                related_components!(&[ReferencedName], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::BindingConflictingModuleExport => Self::quality_source(
                &[ReferencedName],
                related_components!(&[ReferencedName], DiagnosticRelatedLocationKind::ConflictingDeclaration),
            ),
            Self::BindingWrongNameKind => Self::quality_source(
                &[ReferencedName, ExpectedNameKind],
                primary_components!(&[ReferencedName, ExpectedNameKind]),
            ),
            Self::BindingInvalidCallableAbi => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::CallableAbiDirectiveMustNameSupportedAbi),
            ),
            Self::BindingDuplicateCallableAbi => Self::quality_source(
                &[TokenText],
                related_components!(&[TokenText], DiagnosticRelatedLocationKind::FirstDirective),
            ),
            Self::BindingIncoherentAlternativePattern => Self::quality_source(&[], primary_components!(&[])),
            Self::BindingInvalidBoxStoragePolicy => {
                Self::quality_source(&[TokenText], primary_components!(&[TokenText]))
            }
            Self::BindingGenericArgumentCountMismatch => Self::quality_source(
                &[TokenText, ExpectedCount, ActualCount],
                note_components!(
                    &[TokenText, ExpectedCount, ActualCount],
                    DiagnosticNoteKind::GenericArgumentCountMustMatch
                ),
            ),
            Self::BindingPanicArgumentCountMismatch => Self::quality_source(
                &[ActualCount],
                note_components!(&[ActualCount], DiagnosticNoteKind::PanicRequiresOneMessage),
            ),
            Self::BindingNamedPanicArgument => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::PanicMessageRequiresPositionalArgument),
            ),
            Self::BindingOldWithoutInput => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::NameInputAfterOld))
            }
            Self::BindingOldCalled => Self::quality_source(
                &[],
                &[DiagnosticComponentContract::Note {
                    kinds: &[DiagnosticNoteKind::WritePathFromOld],
                    args: &[ReferencedName],
                }],
            ),
            Self::BindingMisplacedParts => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::UsePartsInMarkedImplementation))
            }
            Self::BindingNestedParts => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::SeparatePartsLoops))
            }
            Self::BindingConstructionWithoutParts => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::ConstructFromParts))
            }
            Self::CheckingPartValueNotProvable => Self::quality_source(
                &[],
                note_components!(
                    &[],
                    [
                        DiagnosticNoteKind::YieldOncePerPart,
                        DiagnosticNoteKind::PartsConstructionMustNotBreak,
                    ]
                ),
            ),
            Self::BindingOldInAssertedPostcondition => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::KeepEarlierValueInBody))
            }
            Self::BindingSelfMemberOutsideOld => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::SelfMemberBelongsToOld))
            }
            Self::BindingYieldWithoutRegion => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::YieldBelongsToRegion))
            }
            Self::BindingLoopControlOutsideLoop => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::LoopControlBelongsToLoop),
            ),
            Self::BindingUnaryOperatorCoversOperation => Self::quality_source(
                &[TokenText],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[TokenText] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::KeywordCoversWholeExpression],
                        args: &[],
                    },
                    DiagnosticComponentContract::Suggestion {
                        kind: DiagnosticSuggestionKind::LimitUnaryOperator,
                        applicability: DiagnosticSuggestionApplicability::MaybeApplicable,
                        args: &[],
                    },
                    DiagnosticComponentContract::Suggestion {
                        kind: DiagnosticSuggestionKind::GroupCoveredOperation,
                        applicability: DiagnosticSuggestionApplicability::MaybeApplicable,
                        args: &[],
                    },
                ],
            ),
            Self::BindingSelfOutsideType => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::SelfRequiresEnclosingType),
            ),
            Self::BindingGenericApplicationRequiresName => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::GenericApplicationRequiresDeclaredName),
            ),
            Self::BindingGenericArgumentMustBeConstant => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::GenericArgumentRequiresConstant),
            ),
            Self::BindingGenericArgumentMustBeType => Self::quality_source(
                &[TokenText],
                note_components!(&[TokenText], DiagnosticNoteKind::GenericArgumentRequiresType),
            ),
            Self::BindingMalformedDirectiveArgument => Self::quality_source(
                &[],
                note_components!(
                    &[],
                    [
                        DiagnosticNoteKind::DirectiveArgumentMustHaveCompleteForm,
                        DiagnosticNoteKind::WriteOneConditionInGate,
                    ]
                ),
            ),
            Self::CheckingIncompatibleExpressionType => {
                Self::quality_source(&[ExpectedType, ActualType], primary_components!(&[ExpectedType, ActualType]))
            }
            Self::CheckingMissingViewImplementation
            | Self::CheckingTypeLacksTrait
            | Self::CheckingUnmetViewRefinement => {
                Self::quality_source(&[ExpectedType, ActualType], primary_components!(&[ExpectedType, ActualType]))
            }
            Self::CheckingUniterableSource => Self::quality_source(&[ActualType], primary_components!(&[ActualType])),
            Self::CheckingImplementationNotImported => Self::quality_source(
                &[DeclarationName, ActualType],
                primary_components!(&[DeclarationName, ActualType]),
            ),
            Self::CheckingUndeterminedImplementationParameter => Self::quality_source(
                &[ReferencedName, DeclarationName],
                note_components!(&[ReferencedName, DeclarationName], DiagnosticNoteKind::NameTraitArguments),
            ),
            Self::CheckingInvalidConstructorResult => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingForeignInherentImplementation => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::AddBehaviorOutsideType),
            ),
            Self::CheckingUndecidedGenericArgument => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::WriteGenericArguments),
            ),
            Self::CheckingCallRequired => Self::quality_source(
                &[ReferencedName],
                note_components!(
                    &[ReferencedName],
                    [
                        DiagnosticNoteKind::WrapMethodInLambda,
                        DiagnosticNoteKind::NameOverloadedFunction,
                    ]
                ),
            ),
            Self::CheckingDifferentValueTypes => Self::quality_source(
                &[FirstValueType, ActualType],
                related_components!(&[FirstValueType, ActualType], DiagnosticRelatedLocationKind::FirstValue),
            ),
            Self::CheckingCapacityExceeded => {
                Self::quality_source(&[EmissionFailure], primary_components!(&[EmissionFailure]))
            }
            Self::CheckingIncompatiblePattern => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingRecursiveCondition => Self::quality_source(
                &[DeclarationName],
                note_components!(&[DeclarationName], DiagnosticNoteKind::StateConditionWithoutCycle),
            ),
            Self::CheckingInapplicableMember => Self::quality_source(
                &[ReferencedName, ActualType],
                note_components!(&[ReferencedName, ActualType], DiagnosticNoteKind::MeetMemberImplementation),
            ),
            Self::CheckingGrowingType => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::ContainSameOrSmallerTypes]))
            }
            Self::CheckingSelfTakingTotalFunction => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::DropTotalOrTakeAnotherType]))
            }
            Self::CheckingSelfOwningType => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::KeepSharedOwnerOutside]))
            }
            Self::CheckingEndlessType => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::ContainSameOrSmallerTypes]),
            ),
            Self::CheckingMissingTraitFulfillment | Self::CheckingExtraTraitFulfillment => {
                Self::quality_source(&[TraitMemberName], primary_components!(&[TraitMemberName]))
            }
            Self::CheckingIncompatibleTraitFulfillment => Self::quality_source(
                &[TraitMemberName, TraitFulfillmentMismatch],
                primary_components!(&[TraitMemberName, TraitFulfillmentMismatch]),
            ),
            Self::CheckingDuplicateTraitFulfillment => Self::quality_source(
                &[TraitMemberName],
                related_components!(&[TraitMemberName], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::CheckingMissingForeignCallableDirective => {
                Self::quality_source(&[ExpectedSyntaxKind], primary_components!(&[ExpectedSyntaxKind]))
            }
            Self::CheckingUndeclaredTrustedCapability => Self::quality_source(
                &[ReferencedName],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ReferencedName] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::DeclareTrustedCapability],
                        args: &[ReferencedName],
                    },
                ],
            ),
            Self::CheckingForeignCallableRequiresCapability
            | Self::CheckingUnavailableNativeLinkInput
            | Self::CheckingUnusedTrustedCapability
            | Self::CheckingTrustedCapabilityRequiresTrustedCallable
            | Self::CheckingMutableIndexContractRequired
            | Self::CheckingUnknownUnionVariant => {
                Self::quality_source(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::CheckingForeignAbiTypeUnsupported => {
                Self::quality_source(&[ActualType, CallableAbi], primary_components!(&[ActualType, CallableAbi]))
            }
            Self::CheckingDuplicateNativeSymbol => Self::quality_source(
                &[DeclarationName],
                related_components!(&[DeclarationName], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::CheckingNoApplicableCandidate => {
                Self::quality_source(&[SelectionKind], primary_components!(&[SelectionKind]))
            }
            Self::CheckingIncompatibleCandidate => Self::quality_source(
                &[SelectionKind, SelectionRejections],
                primary_components!(&[SelectionKind, SelectionRejections]),
            ),
            Self::CheckingNoUnnamedConstructor => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingUncallableValue => Self::quality_source(&[ActualType], primary_components!(&[ActualType])),
            Self::CheckingUnnamedArgument => Self::quality_source(
                &[ReferencedName],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ReferencedName] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::NameArgument],
                        args: &[DiagnosticArgName::NamedArgument],
                    },
                ],
            ),
            Self::CheckingMissingInput => Self::quality_source(
                &[InputNames],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[InputNames] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::SupplyInput],
                        args: &[ReferencedName, ExpectedType],
                    },
                ],
            ),
            Self::CheckingUnknownInput => {
                Self::quality_source(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::CheckingAmbiguousCandidate => Self::quality_source(
                &[SelectionKind, SelectionCandidates],
                note_components!(
                    &[SelectionKind, SelectionCandidates],
                    DiagnosticNoteKind::SelectionMustBeDisambiguated
                ),
            ),
            Self::CheckingTargetRepresentationUnavailable => Self::quality_source(
                &[TargetTriple, TargetRepresentation],
                primary_components!(&[TargetTriple, TargetRepresentation]),
            ),
            Self::CheckingTargetCallableAbiUnavailable => {
                Self::quality_source(&[TargetTriple, CallableAbi], primary_components!(&[TargetTriple, CallableAbi]))
            }
            Self::CheckingThreadLocalStaticUnavailable => {
                Self::quality_source(&[TargetTriple], primary_components!(&[TargetTriple]))
            }
            Self::CheckingStaticDependencyOutlivesOwner => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::MarkStaticThreadLocal))
            }
            Self::CheckingStaticLifecycleCycle => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::BreakStaticCycle))
            }
            Self::CheckingStaticSpecializationDivergence => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::FixStaticSelfReferenceArguments))
            }
            Self::CheckingStaticConstraintUnsatisfied => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::MeetStaticConstraints))
            }
            Self::CheckingExternStaticSurfaceUnsupported
            | Self::CheckingExportedStaticSurfaceUnsupported
            | Self::CheckingNativeStaticTypeUnsupported => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingThreadLocalStaticMainThreadType => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::KeepMainThreadStateOwned]),
            ),
            Self::CheckingTargetAbiRepresentationUnsupported => Self::quality_source(
                &[TargetTriple, CallableAbi, TargetRepresentation],
                primary_components!(&[TargetTriple, CallableAbi, TargetRepresentation]),
            ),
            Self::CheckingTargetAlignmentUnsupported => Self::quality_source(
                &[
                    TargetTriple,
                    AlignmentKind,
                    RequiredAlignment,
                    MaximumAlignment,
                ],
                primary_components!(&[
                    TargetTriple,
                    AlignmentKind,
                    RequiredAlignment,
                    MaximumAlignment,
                ]),
            ),
            Self::CheckingDuplicateModuleContributionDirective => Self::quality_source(
                &[ActualSyntaxKind],
                related_components!(&[ActualSyntaxKind], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::CheckingCannotInferExpressionType => Self::quality_source(
                &[ExpressionCategory],
                note_components!(&[ExpressionCategory], DiagnosticNoteKind::TypeInferenceNeedsConstraint),
            ),
            Self::CheckingIgnoredExpressionResult => Self::quality_source(
                &[ActualType],
                note_suggestion_components!(
                    &[ActualType],
                    DiagnosticNoteKind::ExplicitDiscardAcknowledgesResult,
                    DiagnosticSuggestionKind::ExplicitlyDiscardResult,
                    MaybeApplicable
                ),
            ),
            Self::CheckingRangeElementTypeMustBeInteger | Self::CheckingTypeNotConstructible => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingTraitConstraintUnsatisfied => Self::quality_source(
                &[ActualType, ReferencedName],
                note_components!(&[ActualType, ReferencedName], DiagnosticNoteKind::MeetTraitConstraints),
            ),
            Self::CheckingTypeConditionNotSatisfied => Self::quality_source(
                &[ActualType, DeclarationName],
                note_components!(
                    &[ActualType, DeclarationName],
                    [
                        DiagnosticNoteKind::StateConditionForTypeParameters,
                        DiagnosticNoteKind::CallNeedsTypeCondition,
                        DiagnosticNoteKind::ImplementForSatisfyingTypes,
                        DiagnosticNoteKind::EndStaticAnywhere,
                        DiagnosticNoteKind::GuardSelfContainedContent,
                        DiagnosticNoteKind::ShareProductStatic,
                    ]
                ),
            ),
            Self::CheckingTypeConditionFieldNotSatisfied => Self::quality_source(
                &[DeclarationName, ReferencedName, ActualType],
                note_components!(
                    &[DeclarationName, ReferencedName, ActualType],
                    DiagnosticNoteKind::ChangeFieldTypeOrStateCondition
                ),
            ),
            Self::CheckingGenericTypeConstraintUnsatisfied => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::MeetTypeConstraints),
            ),
            Self::CheckingMutuallyBorrowingOwners => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::LetOneValueBorrowTheOther))
            }
            Self::CheckingValueKeptAcrossAwait => Self::quality_source(
                &[ActualType],
                related_note_components!(
                    &[ActualType],
                    DiagnosticRelatedLocationKind::Suspension,
                    DiagnosticNoteKind::EndValueBeforeAwait
                ),
            ),
            Self::CheckingThreadBorrowKeptAcrossAwait => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::Suspension,
                    DiagnosticNoteKind::EndValueBeforeAwait
                ),
            ),
            Self::CheckingUnendingFiniteIterator => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::FiniteIteratorPromise,
                    DiagnosticNoteKind::ShrinkCursorBeforeElement
                ),
            ),
            Self::CheckingInexactRemainingCount => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::RemainingCount,
                    DiagnosticNoteKind::KeepRemainingExact
                ),
            ),
            Self::CheckingFiniteIteratorWithoutIterator
            | Self::CheckingIterableCursorNotIterator
            | Self::CheckingFoldElementNotBool => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingIterableElementMismatch => {
                Self::quality_source(&[ExpectedType, ActualType], primary_components!(&[ExpectedType, ActualType]))
            }
            Self::CheckingFoldCursorNotFinite => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::ImplementFiniteIterator]),
            ),
            Self::CheckingRefinementImplemented => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::ImplementRefinedTrait]))
            }
            Self::CheckingRefinementConstrainsSelf => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::ConstrainRefinedTrait]))
            }
            Self::CheckingRefinementOfRefinement => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::RefineTraitItself]))
            }
            Self::CheckingCopyContractImplemented => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::DeclareCopyableParts]))
            }
            Self::CheckingTraitNotFromParts => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], [DiagnosticNoteKind::ImplementTraitNotFromParts]),
            ),
            Self::CheckingRepeatedPartsTrait => Self::quality_source(
                &[ReferencedName],
                related_note_components!(
                    &[ReferencedName],
                    DiagnosticRelatedLocationKind::FirstTraitName,
                    [DiagnosticNoteKind::NamePartsTraitOnce]
                ),
            ),
            Self::CheckingPartLacksTrait => Self::quality_source(
                &[ExpectedType, ActualType],
                related_note_components!(
                    &[ExpectedType, ActualType],
                    DiagnosticRelatedLocationKind::PartWithoutTrait,
                    [DiagnosticNoteKind::ImplementTraitForPart]
                ),
            ),
            Self::CheckingPartsImplementationSubject => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::ImplementForTypeParameter]),
            ),
            Self::CheckingPartLeavesLoop => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::KeepPartInLoop))
            }
            Self::CheckingHiddenParts => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], [DiagnosticNoteKind::ImplementTraitNotFromParts]),
            ),
            Self::CheckingMisalignedPackedBorrow => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::CopyPackedValueBeforeBorrow]),
            ),
            Self::CheckingDefaultChangesArgument => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], [DiagnosticNoteKind::TakeDefaultSourceByBorrow]),
            ),
            Self::CheckingBorrowsEntryMutableThroughShared => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], [DiagnosticNoteKind::BorrowEntryShared]),
            ),
            Self::CheckingBorrowsEntryOwnedInput => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], [DiagnosticNoteKind::NameOwnedEntryValue]),
            ),
            Self::CheckingGrowingImplementationSearch => Self::quality_source(
                &[ActualType, InterfaceSymbolIdentity],
                note_components!(
                    &[ActualType, InterfaceSymbolIdentity],
                    [DiagnosticNoteKind::NeedTraitForSmallerTypes]
                ),
            ),
            Self::CheckingNoConversion => {
                Self::quality_source(&[ActualType, ExpectedType], primary_components!(&[ActualType, ExpectedType]))
            }
            Self::CheckingTriedValueNotResult | Self::CheckingPropagatedValueNotNullable => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingInvalidConstantExpression => Self::quality_source(
                &[ExpressionCategory],
                note_components!(
                    &[ExpressionCategory],
                    [
                        DiagnosticNoteKind::ConstantExpressionMustBeEvaluable,
                        DiagnosticNoteKind::ConstantDefaultMustBeEvaluable,
                        DiagnosticNoteKind::UseTargetPropertiesInGate,
                    ]
                ),
            ),
            Self::CheckingNonMaterializableConstant => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::KeepUniqueValueInStatic),
            ),
            Self::CheckingInvalidConstantOperation => Self::quality_source(
                &[ConstantOperation],
                note_components!(&[ConstantOperation], DiagnosticNoteKind::ConstantOperationNeedsAcceptedOperands),
            ),
            Self::CheckingConstantLiteralNotRepresentable => {
                Self::quality_source(&[ActualType], primary_components!(&[ActualType]))
            }
            Self::CheckingConstantEvaluationStepLimitExceeded => Self::quality_source(
                &[ActualCount, MaximumCount],
                note_components!(&[ActualCount, MaximumCount], DiagnosticNoteKind::ReduceConstantEvaluationWork),
            ),
            Self::CheckingConstantCallDepthLimitExceeded => Self::quality_source(
                &[ActualCount, MaximumCount],
                note_components!(&[ActualCount, MaximumCount], DiagnosticNoteKind::ReplaceConstantRecursion),
            ),
            Self::CheckingConstantIntegerSizeLimitExceeded => Self::quality_source(
                &[ConstantOperation, ActualCount, MaximumCount],
                note_components!(
                    &[ConstantOperation, ActualCount, MaximumCount],
                    DiagnosticNoteKind::ReduceConstantEvaluationWork
                ),
            ),
            Self::CheckingConstantDivisionByZero => {
                Self::quality_source(&[ConstantOperation], primary_components!(&[ConstantOperation]))
            }
            Self::CheckingConstantValueNotRepresentable => Self::quality_source(
                &[ConstantOperation, ActualType],
                primary_components!(&[ConstantOperation, ActualType]),
            ),
            Self::CheckingCyclicConstantDefinition => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::BreakConstantCycle))
            }
            Self::CheckingConstantEvaluationPanics => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::ConstantMustNotPanic))
            }
            Self::CheckingNoCompatiblePropagationBoundary => Self::quality_source(
                &[PropagationProblem],
                note_components!(&[PropagationProblem], DiagnosticNoteKind::PropagationBoundaryMustMatch),
            ),
            Self::CheckingArrayGeneratorCardinalityNotProvable => Self::quality_source(
                &[ArrayGeneratorCardinalityProblem],
                note_components!(
                    &[ArrayGeneratorCardinalityProblem],
                    [
                        DiagnosticNoteKind::ArrayGeneratorMustYieldOncePerElement,
                        DiagnosticNoteKind::ArrayGeneratorMustNotBreak,
                        DiagnosticNoteKind::ArrayGeneratorNeedsCountedSource,
                        DiagnosticNoteKind::ArrayGeneratorSourceMustMatchLength,
                    ]
                ),
            ),
            Self::CheckingInvalidStoredType => Self::quality_source(
                &[StoredTypeProblem],
                note_components!(&[StoredTypeProblem], DiagnosticNoteKind::StoredTypeRequiresIndirection),
            ),
            Self::CheckingRecursiveTypeRepresentation => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::RepresentationCycleLocation,
                    DiagnosticNoteKind::StoreRecursiveFieldIndirectly
                ),
            ),
            Self::CheckingInvalidLayoutDirective => Self::quality_source(
                &[LayoutProblem],
                note_components!(&[LayoutProblem], DiagnosticNoteKind::TypeLayoutDirectiveForms),
            ),
            Self::CheckingInvalidCopyContract => Self::quality_source(
                &[CopyContractProblem],
                note_components!(&[CopyContractProblem], DiagnosticNoteKind::CopyContractRequirements),
            ),
            Self::CheckingRepeatedArrayElementNotCopyable => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::ConstructArrayElementsIndividually),
            ),
            Self::CheckingInvalidUnionTag => Self::quality_source(
                &[UnionTagProblem],
                note_components!(&[UnionTagProblem], DiagnosticNoteKind::UnionTagDirectiveForms),
            ),
            Self::CheckingTargetMemoryOperationUnavailable => Self::quality_source(
                &[TargetTriple, MemoryOperation],
                primary_components!(&[TargetTriple, MemoryOperation]),
            ),
            Self::CheckingInvalidTargetControlContract => {
                Self::quality_source(&[TargetControlProblem], primary_components!(&[TargetControlProblem]))
            }
            Self::CheckingTargetControlUnsupported => Self::quality_source(
                &[TargetTriple, TargetControlRequirement],
                primary_components!(&[TargetTriple, TargetControlRequirement]),
            ),
            Self::CheckingInvalidAtomicMemoryOrder => {
                Self::quality_source(&[MemoryOperation], primary_components!(&[MemoryOperation]))
            }
            Self::CheckingInvalidCallbackStateContext => Self::quality_source(
                &[CallbackStateProblem],
                note_components!(&[CallbackStateProblem], DiagnosticNoteKind::CallbackStateRequirements),
            ),
            Self::CheckingExecutionRequirementNotProven => Self::quality_source(
                &[ContractObligation],
                note_components!(&[ContractObligation], DiagnosticNoteKind::ExecutionRequirementEvidenceRequired),
            ),
            Self::CheckingTrustedObligationNotProven => Self::quality_source(
                &[ContractObligation],
                note_components!(
                    &[ContractObligation],
                    [
                        DiagnosticNoteKind::TrustedObligationEvidenceRequired,
                        DiagnosticNoteKind::ReachedValueRequirement,
                        DiagnosticNoteKind::RequireConditionOfSubjectType,
                    ]
                ),
            ),
            Self::CheckingEndedRequirementNotStated => Self::quality_source(
                &[ContractObligation],
                note_components!(&[ContractObligation], DiagnosticNoteKind::StateEndOfRequirement),
            ),
            Self::CheckingRequirementNotProven => Self::quality_source(
                &[ContractObligation],
                note_components!(
                    &[ContractObligation],
                    [
                        DiagnosticNoteKind::RequirementEvidenceRequired,
                        DiagnosticNoteKind::StorageEvidenceRequired,
                        DiagnosticNoteKind::CompileTimeRequirementEvidenceRequired,
                        DiagnosticNoteKind::LifecycleRequirementFromType,
                        DiagnosticNoteKind::RequireConditionOfSubjectType,
                    ]
                ),
            ),
            Self::CheckingTrustedWitnessTransferNotProven => Self::quality_source(
                &[DiagnosticArgName::WitnessTransfer],
                note_components!(
                    &[DiagnosticArgName::WitnessTransfer],
                    DiagnosticNoteKind::TrustedWitnessTransferRequired
                ),
            ),
            Self::CheckingConstantCallRequirementNotProven => Self::quality_source(
                &[ExpressionCategory],
                note_components!(
                    &[ExpressionCategory],
                    DiagnosticNoteKind::ConstantCallArgumentsMustSatisfyRequirements
                ),
            ),
            Self::CheckingMissingMutationAuthority => Self::quality_source(
                &[StorageAccess],
                note_components!(
                    &[StorageAccess],
                    [
                        DiagnosticNoteKind::MakeStorageMutable,
                        DiagnosticNoteKind::MakeFieldMutable,
                        DiagnosticNoteKind::WriteThroughBorrow,
                        DiagnosticNoteKind::AssignToNamedStorage
                    ]
                ),
            ),
            Self::CheckingMissingStorageOwnership => Self::quality_source(
                &[StorageAccess],
                note_components!(&[StorageAccess], DiagnosticNoteKind::TakeOwnershipOrCopy),
            ),
            Self::CheckingUnsizedValue => Self::quality_source(
                &[TokenText, ActualType],
                note_components!(&[TokenText, ActualType], DiagnosticNoteKind::BorrowUnsizedStorage),
            ),
            Self::CheckingAbsentValueWithoutNullableType => Self::quality_source(
                &[ExpectedType],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ExpectedType] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::NullableTypeRequired],
                        args: &[ExpectedType],
                    },
                ],
            ),
            Self::CheckingInactiveUnionPayload => Self::quality_source(
                &[StorageAccess],
                note_components!(&[StorageAccess], DiagnosticNoteKind::CheckActiveVariant),
            ),
            Self::CheckingAbsentNullableValue => Self::quality_source(
                &[StorageAccess],
                note_components!(&[StorageAccess], DiagnosticNoteKind::CheckValuePresence),
            ),
            Self::CheckingConflictingBorrow => Self::quality_source(
                &[StorageAccess],
                related_note_components!(
                    &[StorageAccess],
                    DiagnosticRelatedLocationKind::BorrowOrigin,
                    DiagnosticNoteKind::FinishBorrowBeforeAccess
                ),
            ),
            Self::CheckingEscapingStorageDependency => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                    [
                        DiagnosticNoteKind::EscapingStorageDependencyResolution,
                        DiagnosticNoteKind::LimitResultBorrows,
                        DiagnosticNoteKind::LimitWrittenStorage,
                    ]
                ),
            ),
            Self::CheckingStoredStaticBorrow => Self::quality_source(
                &[ReferencedName],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ReferencedName] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::ReturnStaticBorrow],
                        args: &[ReferencedName],
                    },
                ],
            ),
            Self::CheckingUnnamedExternalInResult => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::NameExternalInBorrows))
            }
            Self::CheckingStoredExternalBorrow => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::ReturnExternalBorrow))
            }
            Self::CheckingInputBorrowStoredOutside => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                    DiagnosticNoteKind::StoreValueWithoutBorrows
                ),
            ),
            Self::CheckingUnnamedStaticInResult => Self::quality_source(
                &[ReferencedName],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ReferencedName] },
                    DiagnosticComponentContract::Note {
                        kinds: &[
                            DiagnosticNoteKind::NameStaticInBorrows,
                            DiagnosticNoteKind::NameStaticContentsInBorrows,
                        ],
                        args: &[ReferencedName],
                    },
                ],
            ),
            Self::CheckingUndeclaredResultBorrow => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::LentInput,
                    DiagnosticNoteKind::ResultBorrowRequiresDeclaration
                ),
            ),
            Self::CheckingIsolationNotProven => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::PassIsolatedStorage),
            ),
            Self::CheckingIsolationPromiseNotProven => Self::quality_source(
                &[ReferencedName],
                note_components!(&[ReferencedName], DiagnosticNoteKind::RequireStatedIsolation),
            ),
            Self::CheckingMisplacedTrustedIsolation => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::VouchInTrustedPostcondition))
            }
            Self::CheckingBrokenIsolation => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::LentInput,
                    DiagnosticNoteKind::KeepIsolatedStorageUnreached
                ),
            ),
            Self::CheckingMissingTrustBoundary => Self::quality_source(
                &[],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::AddTrustBoundary],
                        args: &[],
                    },
                ],
            ),
            Self::CheckingRedundantTrustBoundary => Self::quality_source(
                &[],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::RemoveTrustBoundary],
                        args: &[],
                    },
                ],
            ),
            Self::CheckingCircularBorrow => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                    DiagnosticNoteKind::StoreBorrowElsewhere
                ),
            ),
            Self::CheckingBorrowedPartEndsFirst => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                    DiagnosticNoteKind::PutBorrowedPartFirst
                ),
            ),
            Self::CheckingHiddenBorrowStore => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::DependencyStorageOrigin,
                    [
                        DiagnosticNoteKind::StateSelfContainedOrOwnStorage,
                        DiagnosticNoteKind::StoreCopyOrOwnStorage,
                    ]
                ),
            ),
            Self::CheckingHiddenCallableStore => {
                Self::quality_source(&[], note_components!(&[], [DiagnosticNoteKind::LimitCallableWrites]))
            }
            Self::CheckingUnrestoredRawMove => Self::quality_source(
                &[ActualType],
                related_note_components!(
                    &[ActualType],
                    DiagnosticRelatedLocationKind::MovedValueNeeded,
                    DiagnosticNoteKind::WriteMovedValueBack
                ),
            ),
            Self::CheckingStoredLentBorrow => Self::quality_source(
                &[],
                related_note_components!(
                    &[],
                    DiagnosticRelatedLocationKind::LentInput,
                    DiagnosticNoteKind::StoredBorrowRequiresOwnedInput
                ),
            ),
            Self::CheckingUseOfMovedStorage => Self::quality_source(
                &[TokenText],
                related_components!(&[TokenText], DiagnosticRelatedLocationKind::MoveOrigin),
            ),
            Self::CheckingDestructorOwnershipIntroduction => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::StoreCleanupValueElsewhere),
            ),
            Self::CheckingUnprovedDestructorEffects => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::LimitDestructorCallEffects))
            }
            Self::CheckingIncompleteLifecycleStorage => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::RestoreMovedPart),
            ),
            Self::CheckingRefutablePattern => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::RefutablePatternRequiresConditionalContext),
            ),
            Self::CheckingBindingInPatternTest => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::PatternTestMustNotBind))
            }
            Self::CheckingNonExhaustiveMatch => {
                Self::quality_source(&[PatternCoverage], primary_components!(&[PatternCoverage]))
            }
            Self::CheckingUnreachableMatchArm => {
                Self::quality_source(&[PatternUnreachability], primary_components!(&[PatternUnreachability]))
            }
            Self::CheckingUnreachablePatternAlternative => Self::quality_source(
                &[PatternUnreachability],
                related_components!(&[PatternUnreachability], DiagnosticRelatedLocationKind::CoveredByPattern),
            ),
            Self::CheckingOverlappingImplementation => Self::quality_source(
                &[ActualType, ConflictingType, ExpectedType],
                note_components!(
                    &[ActualType, ConflictingType, ExpectedType],
                    [
                        DiagnosticNoteKind::SeparateOverlappingImplementations,
                        DiagnosticNoteKind::UseBuiltInImplementation,
                        DiagnosticNoteKind::LeaveOutPartTrait,
                    ]
                ),
            ),
            Self::CheckingUngroupedImplementationOverloads => Self::quality_source(
                &[ActualType, ConflictingType, ExpectedType],
                note_components!(
                    &[ActualType, ConflictingType, ExpectedType],
                    DiagnosticNoteKind::GroupImplementationOverloads
                ),
            ),
            Self::CheckingInvalidImplementationOverloadHeader => Self::quality_source(
                &[ImplementationOverloadProblem],
                primary_components!(&[ImplementationOverloadProblem]),
            ),
            Self::CheckingInvalidImplementationOverloadArm => Self::quality_source(
                &[ImplementationOverloadProblem],
                note_components!(
                    &[ImplementationOverloadProblem],
                    DiagnosticNoteKind::ListMatchingImplementations
                ),
            ),
            Self::CheckingDuplicateImplementationOverloadArm => Self::quality_source(
                &[ImplementationOverloadProblem],
                related_components!(
                    &[ImplementationOverloadProblem],
                    DiagnosticRelatedLocationKind::FirstDeclaration
                ),
            ),
            Self::CheckingInvalidCallableOverloadArm => {
                Self::quality_source(&[CallableOverloadProblem], primary_components!(&[CallableOverloadProblem]))
            }
            Self::CheckingDuplicateCallableOverloadArm => Self::quality_source(
                &[CallableOverloadProblem],
                related_components!(&[CallableOverloadProblem], DiagnosticRelatedLocationKind::FirstDeclaration),
            ),
            Self::CheckingConflictingCallableOverloadFamily => Self::quality_source(
                &[CallableOverloadProblem],
                related_note_components!(
                    &[CallableOverloadProblem],
                    DiagnosticRelatedLocationKind::ConflictingDeclaration,
                    DiagnosticNoteKind::ListInOneOverloadFamily
                ),
            ),
            Self::CheckingConflictingCallableOverloadSignature => Self::quality_source(
                &[CallableOverloadProblem],
                related_note_components!(
                    &[CallableOverloadProblem],
                    DiagnosticRelatedLocationKind::ConflictingDeclaration,
                    DiagnosticNoteKind::DistinguishOverloadArms
                ),
            ),
            Self::CheckingInvalidNativeLinkDirective => Self::quality_source(
                &[NativeLinkDirectiveProblem],
                primary_components!(&[NativeLinkDirectiveProblem]),
            ),
            Self::CheckingInvalidNativeSymbolDirective => Self::quality_source(
                &[NativeSymbolDirectiveProblem],
                primary_components!(&[NativeSymbolDirectiveProblem]),
            ),
            Self::CheckingForeignCallableRequiresTrusted | Self::CheckingForeignCallableExecutionUnsupported => {
                Self::quality_source(&[CallableAbi], primary_components!(&[CallableAbi]))
            }
            Self::CheckingVariadicCallableContractUnsupported => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingUnknownExecutionProperty
            | Self::CheckingAccessPathClauseUnsupported
            | Self::CheckingExecutionGuaranteeNotProven => {
                Self::quality_source(&[ReferencedName], primary_components!(&[ReferencedName]))
            }
            Self::CheckingScopedExitErrorLost => Self::quality_source(
                &[ActualType],
                related_note_components!(
                    &[ActualType],
                    DiagnosticRelatedLocationKind::ScopedBinding,
                    DiagnosticNoteKind::YieldFromScopedBody
                ),
            ),
            Self::CheckingUnresolvedFinalization => Self::quality_source(
                &[ActualType],
                note_components!(
                    &[ActualType],
                    [
                        DiagnosticNoteKind::ResolveFinalization,
                        DiagnosticNoteKind::CallFinishingMethod
                    ]
                ),
            ),
            Self::CheckingAsyncFinalizationOutsideAsyncCallable => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::FinishBeforeSynchronousEnd),
            ),
            Self::CheckingCallableResultRequired => Self::quality_source(
                &[DeclarationName, ExpectedType],
                note_components!(&[DeclarationName, ExpectedType], DiagnosticNoteKind::ReturnRequiredResult),
            ),
            Self::CheckingElseBodyRequired => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::AddElseBody))
            }
            Self::CheckingTrustedPredicateNotMarked => Self::quality_source(
                &[DeclarationName],
                note_components!(&[DeclarationName], DiagnosticNoteKind::MarkTrustedPredicate),
            ),
            Self::CheckingTypeRequiresFalsePredicate => Self::quality_source(
                &[DeclarationName],
                note_components!(&[DeclarationName], DiagnosticNoteKind::DeclareOppositePredicate),
            ),
            Self::CheckingTargetSelectionNeedsIndirection => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::TargetSelectionNeedsIndirection),
            ),
            Self::CheckingCallableAddressTypeUnsupported => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingFixedLayoutQueryTypeUnsupported => {
                Self::quality_source(&[MemoryOperation], primary_components!(&[MemoryOperation]))
            }
            Self::CheckingTrailingLayoutQueryTypeUnsupported => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingTypeLayoutOverflow => {
                Self::quality_source(&[ActualType, TargetTriple], primary_components!(&[ActualType, TargetTriple]))
            }
            Self::CheckingMemoryPointeeTypeUnsupported => {
                Self::quality_source(&[MemoryOperation], primary_components!(&[MemoryOperation]))
            }
            Self::CheckingTaglessUnionPatternRequiresVariant => Self::quality_source(&[], primary_components!(&[])),
            Self::CheckingPlatformServiceSignatureMismatch => Self::quality_source(
                &[PlatformServiceSignatureProblem],
                primary_components!(&[PlatformServiceSignatureProblem]),
            ),
            Self::CheckingAwaitOutsideAsyncCallable | Self::CheckingTaskStartOutsideAsyncCallable => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::AsynchronousCallableRequired))
            }
            Self::CheckingEntrypointNotAllowed => Self::quality_source(
                &[ActualProductKind],
                note_components!(
                    &[ActualProductKind],
                    DiagnosticNoteKind::EntrypointDirectiveRequiresExecutableProduct
                ),
            ),
            Self::CheckingMissingEntrypoint => {
                Self::quality_source(&[], note_components!(&[], DiagnosticNoteKind::ExecutableEntrypointRequired))
            }
            Self::CheckingDuplicateEntrypoint => Self::quality_source(
                &[ActualCount],
                related_note_components!(
                    &[ActualCount],
                    DiagnosticRelatedLocationKind::FirstDeclaration,
                    DiagnosticNoteKind::ExecutableEntrypointRequired
                ),
            ),
            Self::CheckingEntryCannotBeGeneric
            | Self::CheckingEntryCannotTakeParameters
            | Self::CheckingEntryCannotBeConstant
            | Self::CheckingEntryCannotRequireTrust => Self::quality_source(
                &[],
                note_components!(
                    &[],
                    [
                        DiagnosticNoteKind::ProductEntryRequirements,
                        DiagnosticNoteKind::TestEntryRequirements
                    ]
                ),
            ),
            Self::CheckingInvalidEntrypointResult => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::ProductEntryRequirements),
            ),
            Self::CheckingInvalidTestResult => Self::quality_source(
                &[ActualType],
                note_components!(&[ActualType], DiagnosticNoteKind::TestEntryRequirements),
            ),
            Self::CheckingInvalidTestEntryDirective | Self::CheckingInvalidTestModuleDirective => Self::quality_source(
                &[ActualCount, TokenText],
                note_components!(&[ActualCount, TokenText], DiagnosticNoteKind::TestDirectiveRequirements),
            ),
            Self::CheckingExportDependsOnInternalDeclaration => Self::quality_source(
                &[InterfaceSymbolIdentity],
                related_note_components!(
                    &[InterfaceSymbolIdentity],
                    DiagnosticRelatedLocationKind::RequirementOrigin,
                    DiagnosticNoteKind::PublicDependencyRequired
                ),
            ),
            Self::CheckingDuplicateTestIdentity => Self::quality_source(
                &[DeclarationName],
                related_note_components!(
                    &[DeclarationName],
                    DiagnosticRelatedLocationKind::FirstDeclaration,
                    DiagnosticNoteKind::UniqueTestIdentityRequired
                ),
            ),
            Self::EmissionMissingContribution | Self::EmissionInvalidContribution => Self::quality_artifact(
                &[ArtifactKind, ArtifactOrdinal],
                primary_components!(&[ArtifactKind, ArtifactOrdinal]),
            ),
            Self::EmissionArtifactReadFailed
            | Self::EmissionArtifactOpenFailed
            | Self::EmissionArtifactWriteFailed
            | Self::EmissionArtifactFlushFailed
            | Self::EmissionArtifactCommitFailed => Self::quality_artifact(
                &[ArtifactKind, ArtifactOrdinal, IoErrorKind],
                primary_components!(&[ArtifactKind, ArtifactOrdinal, IoErrorKind]),
            ),
            Self::EmissionArtifactDigestMismatch => Self::quality_artifact(
                &[
                    ArtifactKind,
                    ArtifactOrdinal,
                    ExpectedArtifactDigest,
                    ActualArtifactDigest,
                ],
                primary_components!(&[
                    ArtifactKind,
                    ArtifactOrdinal,
                    ExpectedArtifactDigest,
                    ActualArtifactDigest,
                ]),
            ),
            Self::EmissionArtifactLengthMismatch => Self::quality_artifact(
                &[
                    ArtifactKind,
                    ArtifactOrdinal,
                    ExpectedByteCount,
                    ActualByteCount,
                ],
                primary_components!(&[
                    ArtifactKind,
                    ArtifactOrdinal,
                    ExpectedByteCount,
                    ActualByteCount,
                ]),
            ),
            Self::EmissionManagedPublicationUnsupported
            | Self::EmissionGenerationCollision
            | Self::EmissionGenerationManifestInvalid => Self::quality_artifact(
                &[ArtifactKind, ArtifactOrdinal],
                primary_components!(&[ArtifactKind, ArtifactOrdinal]),
            ),
            Self::RetainedGenerationInvalid => Self::quality_artifact(
                &[FilePath, DiagnosticArgName::RetainedGenerationProblem],
                primary_components!(&[FilePath, DiagnosticArgName::RetainedGenerationProblem]),
            ),
            Self::RetainedArtifactLengthMismatch => Self::quality_artifact(
                &[FilePath, ExpectedByteCount, ActualByteCount],
                primary_components!(&[FilePath, ExpectedByteCount, ActualByteCount]),
            ),
            Self::RetainedArtifactDigestMismatch => Self::quality_artifact(
                &[FilePath, ExpectedArtifactDigest, ActualArtifactDigest],
                primary_components!(&[FilePath, ExpectedArtifactDigest, ActualArtifactDigest]),
            ),
            Self::BuildStorageMetadataInvalid => Self::quality_artifact(
                &[FilePath, DocumentParseKind],
                primary_components!(&[FilePath, DocumentParseKind]),
            ),
            Self::BuildStorageRevisionMismatch => Self::quality_artifact(
                &[FilePath, ExpectedRevision, ActualRevision],
                primary_components!(&[FilePath, ExpectedRevision, ActualRevision]),
            ),
            Self::BuildStorageIoFailed => Self::quality_artifact(
                &[FilePath, DiagnosticArgName::StorageOperation, IoErrorKind],
                primary_components!(&[FilePath, DiagnosticArgName::StorageOperation, IoErrorKind]),
            ),
            Self::BuildStorageUnsafePath | Self::RetainedBuildStateUnavailable | Self::BuildStorageCancelled => {
                Self::quality_artifact(&[FilePath], primary_components!(&[FilePath]))
            }
            Self::EmissionFailed => Self::quality_artifact(
                &[ActualProductIdentity, TargetTriple, EmissionFailure],
                primary_components!(&[ActualProductIdentity, TargetTriple, EmissionFailure]),
            ),
            Self::EmissionTargetMismatch => Self::quality_artifact(
                &[
                    ActualProductIdentity,
                    ExpectedTargetTriple,
                    ActualTargetTriple,
                ],
                primary_components!(&[
                    ActualProductIdentity,
                    ExpectedTargetTriple,
                    ActualTargetTriple,
                ]),
            ),
            Self::EmissionProductMismatch => Self::quality_artifact(
                &[ActualProductIdentity, ExpectedPackageIdentity],
                primary_components!(&[ActualProductIdentity, ExpectedPackageIdentity]),
            ),
            Self::CodegenUnsupportedTarget | Self::CodegenTargetMachineUnavailable => Self::quality_artifact(
                &[CodegenBackendIdentity, TargetTriple],
                primary_components!(&[CodegenBackendIdentity, TargetTriple]),
            ),
            Self::CodegenUnbuiltTarget => Self::quality_artifact(
                &[CodegenBackendIdentity, TargetTriple, CodegenBackendReport],
                primary_components!(&[CodegenBackendIdentity, TargetTriple, CodegenBackendReport]),
            ),
            Self::CodegenInvalidConfiguration => Self::quality_artifact(
                &[CodegenBackendIdentity, TargetTriple],
                primary_components!(&[CodegenBackendIdentity, TargetTriple]),
            ),
            Self::CodegenLimitExceeded => Self::quality_artifact(
                &[
                    CodegenBackendIdentity,
                    TargetTriple,
                    DiagnosticArgName::CodegenLimit,
                ],
                primary_components!(&[
                    CodegenBackendIdentity,
                    TargetTriple,
                    DiagnosticArgName::CodegenLimit
                ]),
            ),
            Self::CodegenBackendLibraryFailed => Self::quality_artifact(
                &[CodegenBackendIdentity, TargetTriple, CodegenBackendReport],
                primary_components!(&[CodegenBackendIdentity, TargetTriple, CodegenBackendReport,]),
            ),
            Self::CodegenBackendToolExited => Self::quality_artifact(
                &[
                    CodegenBackendIdentity,
                    TargetTriple,
                    FilePath,
                    ExternalToolExit,
                ],
                primary_components!(&[
                    CodegenBackendIdentity,
                    TargetTriple,
                    FilePath,
                    ExternalToolExit,
                ]),
            ),
            Self::CodegenUnsupportedArtifact => Self::quality_artifact(
                &[CodegenBackendIdentity, TargetTriple, ArtifactKind],
                primary_components!(&[CodegenBackendIdentity, TargetTriple, ArtifactKind]),
            ),
            Self::CodegenArtifactConstructionFailed => Self::quality_artifact(
                &[
                    CodegenBackendIdentity,
                    TargetTriple,
                    ArtifactKind,
                    CodegenBackendReport,
                ],
                primary_components!(&[
                    CodegenBackendIdentity,
                    TargetTriple,
                    ArtifactKind,
                    CodegenBackendReport
                ]),
            ),
            Self::NativeProductPreparationFailed => Self::quality_artifact(
                &[
                    ActualProductIdentity,
                    TargetTriple,
                    NativeProductFailureKind,
                ],
                primary_components!(&[
                    ActualProductIdentity,
                    TargetTriple,
                    NativeProductFailureKind
                ]),
            ),
            Self::LinkerUnsupportedTarget
            | Self::LinkerUnsupportedProduct
            | Self::LinkerUnsupportedInput
            | Self::LinkerUnsupportedInputMode
            | Self::LinkerUnsupportedOutput
            | Self::LinkerUnsupportedSearchPath
            | Self::LinkerUnsupportedLinkModel
            | Self::LinkerUnsupportedDeadStrip
            | Self::LinkerUnsupportedSectionGarbageCollection
            | Self::LinkerUnsupportedDebug
            | Self::LinkerUnsupportedSubsystem
            | Self::LinkerUnsupportedSymbol
            | Self::LinkerUnsupportedStartup
            | Self::LinkerUnsupportedRuntime
            | Self::LinkerUnsupportedOptimization => {
                Self::quality_artifact(&[LinkRequirement], primary_components!(&[LinkRequirement]))
            }
            Self::LinkerInputMissing => Self::quality_artifact(
                &[
                    InputIndex,
                    LinkRequirement,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[InputIndex, LinkRequirement,]),
            ),
            Self::LinkerInputReadFailed => Self::quality_artifact(
                &[
                    InputIndex,
                    LinkRequirement,
                    IoErrorKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[InputIndex, LinkRequirement, IoErrorKind,]),
            ),
            Self::LinkerOutputReadFailed => Self::quality_artifact(
                &[
                    ArtifactOrdinal,
                    LinkRequirement,
                    FilePath,
                    IoErrorKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ArtifactOrdinal, LinkRequirement, FilePath, IoErrorKind,]),
            ),
            Self::LinkerStaleOutputRemovalFailed => Self::quality_artifact(
                &[
                    FilePath,
                    IoErrorKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[FilePath, IoErrorKind,]),
            ),
            Self::LinkerOutputMissing | Self::LinkerOutputInvalid => Self::quality_artifact(
                &[
                    ArtifactOrdinal,
                    LinkRequirement,
                    FilePath,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ArtifactOrdinal, LinkRequirement, FilePath,]),
            ),
            Self::LinkerArgumentNotUnicode => Self::quality_artifact(
                &[
                    FilePath,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[FilePath]),
            ),
            Self::LinkerDriverUnavailable | Self::LinkerResourceExhausted => Self::quality_artifact(
                &[TargetTriple, ActualProductIdentity, LinkerDriverIdentity],
                link_plan_components!(&[]),
            ),
            Self::LinkerDriverIncompatible | Self::LinkerInvocationFailed => Self::quality_artifact(
                &[TargetTriple, ActualProductIdentity, LinkerDriverIdentity],
                link_plan_components!(&[]),
            ),
            Self::LinkerOptimizationReportInvalid => Self::quality_artifact(
                &[
                    LinkOptimizationReportProblem,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ActualProductIdentity, LinkOptimizationReportProblem]),
            ),
            Self::LinkerResponseFileFailed => Self::quality_artifact(
                &[
                    ExternalToolOperation,
                    FilePath,
                    IoErrorKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ExternalToolOperation, FilePath, IoErrorKind,]),
            ),
            Self::LinkerExternalToolIoFailed => Self::quality_artifact(
                &[
                    ExternalToolOperation,
                    IoErrorKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ExternalToolOperation, IoErrorKind,]),
            ),
            Self::LinkerExternalToolContractFailed => Self::quality_artifact(
                &[
                    ExternalToolOperation,
                    ExternalToolFailureKind,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                link_plan_components!(&[ExternalToolOperation, ExternalToolFailureKind,]),
            ),
            Self::LinkerExternalToolExitedUnsuccessfully => Self::quality_artifact(
                &[
                    ExternalToolExit,
                    TargetTriple,
                    ActualProductIdentity,
                    LinkerDriverIdentity,
                ],
                &[
                    DiagnosticComponentContract::PrimaryMessage { args: &[ExternalToolExit] },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::LinkPlanContext],
                        args: &[ActualProductIdentity, TargetTriple, LinkerDriverIdentity],
                    },
                    DiagnosticComponentContract::Note {
                        kinds: &[DiagnosticNoteKind::ExternalToolExitRequiresCorrection],
                        args: &[],
                    },
                ],
            ),
        }
    }

    const fn quality_invocation(
        args: &'static [DiagnosticArgName],
        components: &'static [DiagnosticComponentContract],
    ) -> DiagnosticQualityContract {
        DiagnosticQualityContract::invocation(args, components)
    }

    const fn quality_external(
        args: &'static [DiagnosticArgName],
        components: &'static [DiagnosticComponentContract],
    ) -> DiagnosticQualityContract {
        DiagnosticQualityContract::external(args, components)
    }

    const fn quality_source(
        args: &'static [DiagnosticArgName],
        components: &'static [DiagnosticComponentContract],
    ) -> DiagnosticQualityContract {
        DiagnosticQualityContract::source(args, components)
    }

    const fn quality_artifact(
        required_args: &'static [DiagnosticArgName],
        components: &'static [DiagnosticComponentContract],
    ) -> DiagnosticQualityContract {
        DiagnosticQualityContract::artifact(required_args, components)
    }
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceId, SourceSpan, TextRange, TextSize};
    use bray_syntax::SyntaxKind;

    use crate::{
        Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
        DiagnosticNoteKind, DiagnosticQualityIssue, DiagnosticRelatedLocation, DiagnosticRelatedLocationKind,
        SeverityKind,
    };

    #[test]
    fn every_actionable_suggestion_has_an_explanatory_note() {
        for &kind in DiagnosticKind::ALL {
            let contract = kind.quality_contract();

            assert!(
                !contract.requires_suggestion() || contract.requires_note(),
                "{kind:?} requires a suggestion without an explanatory note"
            );
        }
    }

    #[test]
    fn quality_contracts_reject_missing_structure_and_accept_complete_producers() {
        let span = SourceSpan::from_text(SourceId::new(0), TextRange::empty(TextSize::new(4)));

        let incomplete = Diagnostic::new(DiagnosticKind::SyntaxExpectedToken, SeverityKind::Error);

        assert_eq!(
            DiagnosticKind::SyntaxExpectedToken
                .quality_contract()
                .unmet_requirements(&incomplete),
            [
                DiagnosticQualityIssue::MissingPrimarySpan,
                DiagnosticQualityIssue::MissingTypedContext,
            ],
        );

        let complete = incomplete
            .with_primary_span(span)
            .with_arg(DiagnosticArg::expected_syntax_kind(SyntaxKind::CloseParenToken))
            .with_arg(DiagnosticArg::actual_syntax_kind(SyntaxKind::EndOfFileToken))
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ExpectedTokenInsertionPoint, span));

        assert!(
            DiagnosticKind::SyntaxExpectedToken
                .quality_contract()
                .unmet_requirements(&complete)
                .is_empty()
        );

        let external = Diagnostic::new(DiagnosticKind::SourceFileReadFailed, SeverityKind::Error)
            .with_arg(DiagnosticArg::file_path("main.bray"));

        assert_eq!(
            DiagnosticKind::SourceFileReadFailed
                .quality_contract()
                .unmet_requirements(&external),
            [
                DiagnosticQualityIssue::MissingTypedContext,
                DiagnosticQualityIssue::MissingComponent,
            ],
        );
    }

    #[test]
    fn related_location_contracts_reject_the_primary_location() {
        let span = SourceSpan::from_text(SourceId::new(0), TextRange::empty(TextSize::new(4)));

        let diagnostic = Diagnostic::new(DiagnosticKind::CheckingDuplicateNativeSymbol, SeverityKind::Error)
            .with_primary_span(span)
            .with_arg(DiagnosticArg::declaration_name(crate::DiagnosticName::new("native_write")))
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidForeignBoundary, span))
            .with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::FirstDeclaration,
                span,
            ));

        assert_eq!(
            DiagnosticKind::CheckingDuplicateNativeSymbol
                .quality_contract()
                .unmet_requirements(&diagnostic),
            [DiagnosticQualityIssue::InvalidRelatedLocation]
        );
    }

    #[test]
    fn quality_contracts_reject_ambiguous_component_content() {
        let duplicate_argument = Diagnostic::new(DiagnosticKind::RequestReservedPackageIdentity, SeverityKind::Error)
            .with_arg(DiagnosticArg::referenced_name(crate::DiagnosticName::new("first")))
            .with_arg(DiagnosticArg::referenced_name(crate::DiagnosticName::new("second")));

        assert_eq!(
            duplicate_argument
                .kind()
                .quality_contract()
                .unmet_requirements(&duplicate_argument),
            [DiagnosticQualityIssue::DuplicateArgument]
        );

        let span = SourceSpan::from_text(SourceId::new(1), TextRange::empty(TextSize::new(0)));
        let label = DiagnosticLabel::secondary(DiagnosticLabelKind::InvalidForeignBoundary, span);

        let duplicate_label = Diagnostic::new(DiagnosticKind::RequestInvalidWorkerBudget, SeverityKind::Error)
            .with_arg(DiagnosticArg::worker_count(0))
            .with_label(label.clone())
            .with_label(label)
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::WorkerBudgetMustBePositive));

        assert_eq!(
            duplicate_label.kind().quality_contract().unmet_requirements(&duplicate_label),
            [DiagnosticQualityIssue::DuplicateAction]
        );
    }
}
