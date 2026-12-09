/// Closed package-interface field categories used by structural failures.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceValidationField {
    /// File magic.
    Magic,
    /// Wire-format revision.
    FormatRevision,
    /// Language semantic revision.
    LanguageRevision,
    /// Byte-order marker.
    ByteOrderMarker,
    /// Required compatibility flags.
    RequiredFlags,
    /// Declared complete file length.
    DeclaredFileLength,
    /// Section-directory offset.
    DirectoryOffset,
    /// End offset of the implementation directory.
    DirectoryEnd,
    /// Section-directory length.
    DirectoryLength,
    /// Semantic content hash.
    ContentHash,
    /// Exact artifact hash.
    ArtifactHash,
    /// Section tag.
    SectionTag,
    /// Section revision.
    SectionRevision,
    /// Section compatibility policy.
    SectionCompatibility,
    /// Section payload encoding.
    SectionEncoding,
    /// Section payload offset.
    SectionOffset,
    /// Encoded byte length.
    EncodedLength,
    /// Decoded byte length.
    DecodedLength,
    /// Declared record count.
    RecordCount,
    /// Record byte offset.
    RecordOffset,
    /// Record byte length.
    RecordLength,
    /// Record payload.
    RecordPayload,
    /// UTF-8 string value.
    String,
    /// String-table index.
    StringIndex,
    /// Package name.
    PackageName,
    /// Package version.
    PackageVersion,
    /// Product name.
    ProductName,
    /// Symbol name.
    SymbolName,
    /// Symbol category.
    SymbolKind,
    /// Declaration or lookup-path accessibility.
    Visibility,
    /// Containing declaration or container.
    Container,
    /// Owning record or declaration.
    Owner,
    /// Subject record or declaration.
    Subject,
    /// Semantic role.
    Role,
    /// Owner-relative ordinal.
    Ordinal,
    /// Dependency identity or slot.
    Dependency,
    /// Cross-record reference.
    Reference,
    /// Generic table index.
    Index,
    /// Declaration identity.
    Declaration,
    /// Callable parameter.
    Parameter,
    /// Generic or callable argument.
    Argument,
    /// Semantic type.
    Type,
    /// Constant value or term.
    Constant,
    /// Checked template.
    Template,
    /// Nested schema or payload revision.
    SchemaRevision,
    /// Stable semantic identity.
    Identity,
    /// Stored digest.
    Hash,
    /// Runtime-requirements contract.
    RuntimeRequirements,
    /// Implementation configuration.
    Configuration,
    /// Target property.
    TargetProperty,
    /// Implementation entry offset.
    EntryOffset,
    /// Implementation entry length.
    EntryLength,
    /// Implementation entry encoding.
    EntryEncoding,
    /// Implementation entry category.
    EntryKind,
    /// Stable ordering contract.
    Ordering,
    /// Reserved bytes that must be zero.
    ReservedBytes,
    /// Discriminator that selects an implementation payload within its owner.
    PayloadDiscriminator,
    /// Zero padding after the used part of a payload discriminator.
    PayloadDiscriminatorPadding,
    /// Number of payloads in an executable template family.
    FamilySize,
    /// Platform service that an implementation payload provides.
    PlatformService,
    /// Module path of an external symbol key.
    ModulePath,
    /// Shape tag of a symbol reference.
    SymbolReferenceShape,
    /// Constant term table slot.
    ConstantTerm,
    /// Constant value table slot.
    ConstantValue,
    /// Generic substitution table slot.
    Substitution,
    /// Callable instance table slot.
    CallableInstance,
    /// Trait application table slot.
    TraitApplication,
    /// Dependency contract table slot.
    DependencyContract,
    /// Implementation instance table slot.
    ImplementationInstance,
    /// Input slot of a declaration template.
    TemplateInput,
    /// Temporary slot of a declaration template.
    TemplateTemporary,
    /// Postcondition slot of a declaration template.
    TemplatePostcondition,
    /// Node slot of a declaration template.
    TemplateNode,
    /// Shape tag of a symbol key component.
    SymbolKeyShape,
    /// Shape tag of a declaration identity.
    DeclarationIdentityShape,
    /// Entry of the semantic record directory.
    SemanticDirectoryEntry,
    /// Kind tag of a semantic record directory entry.
    SemanticRecordKind,
    /// Variant tag of a semantic value outside any named family.
    SemanticValueVariant,
    /// Runtime capability tag.
    RuntimeCapability,
    /// Execution lane requirement tag.
    ExecutionLaneRequirement,
    /// Kind tag of a symbol relationship.
    RelationshipKind,
    /// Mutation flag of a symbol relationship.
    RelationshipMutation,
    /// Kind tag of a product.
    ProductKind,
    /// Key of a compiler-known symbol reference.
    CompilerKnownReference,
    /// Runtime selection tag.
    RuntimeKind,
    /// Value kind tag of a target property.
    TargetPropertyValueKind,
    /// Boolean value of a target property.
    TargetPropertyBoolean,
    /// Target architecture tag.
    Architecture,
    /// Target object format tag.
    ObjectFormat,
    /// Target endianness tag.
    Endianness,
    /// Frame calling convention tag.
    FrameAbi,
    /// Kind tag of an implementation specialization argument.
    SpecializationArgumentKind,
    /// Producer optimization level tag.
    OptimizationLevel,
    /// Producer size preference tag.
    SizePreference,
    /// Producer debug information mode tag.
    DebugInformation,
    /// Producer reproducibility level tag.
    Reproducibility,
    /// Producer runtime observation mode tag.
    RuntimeObservations,
    /// Direction tag of a native boundary.
    NativeDirection,
    /// Kind tag of a native boundary.
    NativeBoundaryKind,
    /// Identity shape tag of a native symbol.
    NativeSymbolIdentity,
    /// Version presence tag of a native symbol.
    NativeSymbolVersion,
    /// Binding tag of a native symbol.
    NativeSymbolBinding,
    /// Presence tag of a native symbol.
    NativeSymbolPresence,
    /// Kind tag of a native link request.
    NativeLinkKind,
    /// Identity payload entry of an implementation artifact.
    IdentityPayload,
    /// Target identity of a runtime requirement.
    TargetIdentity,
    /// Panic calling convention of a runtime requirement.
    PanicAbi,
    /// Coherence record index listed by an implementation.
    CoherenceIndex,
    /// Runtime identity named by an implementation configuration.
    RuntimeIdentity,
    /// Public surface identity of a package interface.
    PublicSurface,
    /// Library name of a native link requirement.
    NativeLinkName,
    /// Pointer width of a target machine, in bits.
    PointerWidth,
    /// Pointer alignment of a target machine, in bytes.
    PointerAlignment,
    /// Stack alignment of a target machine, in bytes.
    StackAlignment,
    /// Inner iteration count of a performance observation interval.
    InnerIterations,
    /// Protected asynchronous frame identity.
    ProtectedFrame,
    /// Runtime ABI version.
    RuntimeAbiVersion,
    /// Source range of a provenance record.
    ProvenanceRange,
    /// Generic structural value.
    Value,
    /// Field of an executable template payload.
    ExecutableTemplate(crate::ExecutableTemplateField),
}
