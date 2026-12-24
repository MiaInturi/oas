use std::io::{Cursor, Write};
use std::path::Path;

use oas_bundler::{BundleReport, bundle_archive, bundle_archive_with_diagnostics};
use zip::{ZipWriter, write::SimpleFileOptions};

const ROOT: &str = "docs/openapi.yaml";
const API: &str = "openapi: 3.0.3\ninfo: {title: Pets, version: '1'}\npaths:\n  /pets:\n    $ref: paths/pets.yaml";

fn report(files: &[(&str, &str)]) -> BundleReport {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let result = bundle_archive_with_diagnostics(&bytes, ROOT, |_, _, _| {});
    let original = bundle_archive(&bytes, ROOT);
    assert_eq!(
        original.as_ref().map_err(ToString::to_string),
        result.result.as_ref().map_err(ToString::to_string)
    );
    result
}

#[test]
fn reports_the_referrer_and_normalized_missing_file() {
    let result = report(&[
        (ROOT, API),
        (
            "docs/paths/pets.yaml",
            "# ../common.yaml\nget:\n  $ref: '../common.yaml'",
        ),
    ]);
    assert_eq!(
        result.result.unwrap_err().to_string(),
        "File not found in ZIP: docs/common.yaml"
    );
    let [error] = result.errors.as_slice() else {
        panic!()
    };
    assert_eq!(error.code, "REF_NOT_FOUND");
    assert_eq!(
        error.file_path.as_deref(),
        Some(Path::new("docs/paths/pets.yaml"))
    );
    assert_eq!(error.reference.as_deref(), Some("../common.yaml"));
    assert_eq!((error.line, error.column), (Some(3), Some(9)));
}

#[test]
fn omits_ambiguous_line_numbers() {
    let result = report(&[(
        ROOT,
        "openapi: 3.1.0\npaths:\n  /pets: {$ref: missing.yaml}\n  /owners: {$ref: missing.yaml}",
    )]);
    assert_eq!(result.errors[0].line, None);
    assert_eq!(result.errors[0].column, None);
}

#[test]
fn points_at_syntax_errors_in_the_target() {
    let result = report(&[
        (ROOT, API),
        ("docs/paths/pets.yaml", "get:\n  parameters: ]"),
    ]);
    let error = &result.errors[0];
    assert_eq!(error.code, "INVALID_YAML");
    assert_eq!(
        error.file_path.as_deref(),
        Some(Path::new("docs/paths/pets.yaml"))
    );
    assert_eq!(error.line, Some(2));
    assert!(error.column.is_some());
    assert_eq!(
        result.result.unwrap_err().to_string(),
        "Invalid YAML in docs/paths/pets.yaml"
    );

    let result = report(&[
        (ROOT, &API.replace("pets.yaml", "pets.json")),
        ("docs/paths/pets.json", "{\n  \"get\": ]"),
    ]);
    assert_eq!(result.errors[0].code, "INVALID_JSON");
    assert_eq!(result.errors[0].line, Some(2));
}

#[test]
fn keeps_mapping_only_failures_recoverable() {
    let result = report(&[
        (
            ROOT,
            "openapi: 3.0.3
info: {title: Pets, version: '1'}
paths: {}
components:
  schemas:
    Pet:
      discriminator:
        propertyName: kind
        mapping: {cat: cat.yaml, dog: dog.yaml}",
        ),
        ("docs/dog.yaml", "type: ]"),
    ]);
    let schema = result.result.unwrap();
    assert_eq!(
        schema["components"]["schemas"]["Pet"]["discriminator"]["mapping"]["cat"],
        "cat.yaml"
    );
    assert_eq!(result.errors.len(), 2);
    assert_eq!(result.errors[0].code, "REF_NOT_FOUND");
    assert_eq!(result.errors[1].code, "INVALID_YAML");
}

#[test]
fn ignores_unrelated_files_and_preserves_a_valid_bundle() {
    let result = report(&[
        (ROOT, API),
        (
            "docs/paths/pets.yaml",
            "get: {responses: {'200': {description: OK}}}",
        ),
        ("docs/unused.yaml", "type: ]"),
    ]);
    assert!(result.errors.is_empty());
    assert!(result.result.unwrap()["paths"]["/pets"]["get"].is_object());
}

#[test]
fn internal_pointers_and_invalid_archives_are_distinct() {
    let result = report(&[(ROOT, &API.replace("paths/pets.yaml", "'#/paths/~1missing'"))]);
    assert_eq!(result.errors[0].code, "INVALID_REF");
    assert_eq!(result.errors[0].line, Some(5));
    let invalid = bundle_archive_with_diagnostics(b"not a zip", ROOT, |_, _, _| {});
    assert_eq!(invalid.errors[0].code, "INVALID_ARCHIVE");
    assert!(invalid.errors[0].file_path.is_none());
}

#[test]
fn collects_authoring_errors_without_rejecting_the_schema() {
    let result = report(&[
        (ROOT, &API.replace("title: Pets, ", "")),
        (
            "docs/paths/pets.yaml",
            "get: {operationId: listPets, responses: {}}\npost: {operationId: listPets}\nput: false",
        ),
    ]);
    assert!(result.result.is_ok());
    let codes: Vec<_> = result.errors.iter().map(|error| error.code).collect();
    assert_eq!(
        codes,
        [
            "INVALID_INFO",
            "DUPLICATE_OPERATION_ID",
            "INVALID_RESPONSES",
            "INVALID_OPERATION"
        ]
    );
    assert_eq!(
        result.errors[1].file_path.as_deref(),
        Some(Path::new("docs/paths/pets.yaml"))
    );
    assert_eq!(
        result.errors[1].pointer.as_deref(),
        Some("/paths/~1pets/post")
    );
}

#[test]
fn nested_invalid_refs_and_cycles_identify_the_failing_source() {
    for value in ["42", "pets.yaml"] {
        let result = report(&[
            (ROOT, API),
            ("docs/paths/pets.yaml", &format!("$ref: {value}")),
        ]);
        let error = &result.errors[0];
        assert_eq!(error.code, "INVALID_REF");
        assert_eq!(
            error.file_path.as_deref(),
            Some(Path::new("docs/paths/pets.yaml"))
        );
    }
}

#[test]
fn redirected_pointer_keeps_the_inner_referrer() {
    let result = report(&[
        (
            ROOT,
            &API.replace("paths/pets.yaml", "paths/index.yaml#/pets/get"),
        ),
        ("docs/paths/index.yaml", "pets: {$ref: missing.yaml}"),
    ]);
    let error = &result.errors[0];
    assert_eq!(
        error.file_path.as_deref(),
        Some(Path::new("docs/paths/index.yaml"))
    );
    assert_eq!(error.reference.as_deref(), Some("missing.yaml"));
}

#[test]
fn resolved_target_is_separate_from_referrer_and_wire_format() {
    use oas_bundler::DiagnosticReason;
    let result = report(&[(
        ROOT,
        &API.replace("paths/pets.yaml", "'../Models/Pet%20Owner.yaml#/Owner'"),
    )]);
    let issue = &result.errors[0];
    assert_eq!(
        issue.reason,
        DiagnosticReason::MissingFile("Models/Pet Owner.yaml".into())
    );
    assert_eq!(issue.file_path.as_deref(), Some(Path::new(ROOT)));
    assert_eq!(
        issue.reference.as_deref(),
        Some("../Models/Pet%20Owner.yaml#/Owner")
    );
    let wire = serde_json::to_value(issue).unwrap();
    assert!(wire.get("reason").is_none());
    assert_eq!(
        wire["message"],
        "File not found in ZIP: Models/Pet Owner.yaml"
    );
}

#[test]
fn reasons_distinguish_fields_and_preserve_operation_values() {
    use oas_bundler::{DiagnosticReason as Reason, OperationProblem};
    let result = report(&[(
        ROOT,
        "openapi: 3.0.3
paths:
  /a~b/{id}:
    get: {operationId: findPet, responses: {}}
    put: {operationId: findPet, responses: {}}",
    )]);
    assert_eq!(result.errors[0].reason, Reason::InvalidTitle);
    assert_eq!(result.errors[1].reason, Reason::InvalidVersion);
    assert_eq!(
        result.errors[2].reason,
        Reason::Operation {
            method: "put".into(),
            path: "/a~b/{id}".into(),
            problem: OperationProblem::DuplicateId("findPet".into()),
        }
    );
}

#[test]
fn distinguishes_invalid_archive_paths_and_reference_failures() {
    use oas_bundler::DiagnosticReason as Reason;
    let invalid = report(&[(ROOT, API), ("../escape.yaml", "paths: {}")]);
    assert_eq!(
        invalid.errors[0].reason,
        Reason::InvalidPath("../escape.yaml".into())
    );
    for (reference, expected) in [
        ("'#/missing'", Reason::MissingPointer("#/missing".into())),
        ("7", Reason::ExpectedRefString),
        (
            "'https://example.org/pet.yaml'",
            Reason::ExternalReference("https://example.org/pet.yaml".into()),
        ),
    ] {
        let result = report(&[(ROOT, &API.replace("paths/pets.yaml", reference))]);
        assert_eq!(result.errors[0].reason, expected);
    }
}

#[test]
fn each_recoverable_parse_error_has_its_own_cause() {
    use oas_bundler::DiagnosticReason as Reason;
    let result = report(&[
        (
            ROOT,
            "openapi: 3.0.3
info: {title: Pets, version: '1'}
paths: {}
components:
  schemas:
    Pet:
      discriminator:
        propertyName: kind
        mapping: {cat: cat.yaml, dog: dog.json, fish: fish.yaml}",
        ),
        ("docs/cat.yaml", "type: ]"),
        ("docs/dog.json", "{"),
    ]);
    assert!(result.result.is_ok());
    assert!(matches!(result.errors[0].reason, Reason::Yaml(_)));
    assert_eq!(
        result.errors[1].reason,
        Reason::Json {
            unexpected_eof: true
        }
    );
    assert_eq!(
        result.errors[2].reason,
        Reason::MissingFile("docs/fish.yaml".into())
    );
}
