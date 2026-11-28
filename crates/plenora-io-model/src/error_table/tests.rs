use super::*;

#[test]
fn rules_are_unique_and_construct_the_declared_error() {
    for (index, rule) in ERROR_RULES.iter().enumerate() {
        assert!(!ERROR_RULES[..index]
            .iter()
            .any(|other| other.situation == rule.situation));
        let error = rule.situation.error();
        assert_eq!(
            (error.category, error.phase, error.code),
            (rule.category, rule.phase, rule.code)
        );
        assert!(!error.message.contains("  "));
    }
}

#[test]
fn situation_is_internal_and_preserves_serialized_errors() {
    for rule in ERROR_RULES.iter().chain(CONSTRUCTOR_RULES) {
        let actual = rule.situation.error();
        let previous = PlenoraIoError::redatto(
            rule.code,
            rule.category,
            rule.phase,
            RemoteEffect::None,
            RetryDisposition::Never,
            &PublicMessage::Curated(rule.message),
        );
        assert_eq!(actual.situazione, Some(rule.situation));
        assert_eq!(previous.situazione, None);
        assert_eq!(
            serde_json::to_vec(&actual).unwrap(),
            serde_json::to_vec(&previous).unwrap()
        );
        let decoded: PlenoraIoError =
            serde_json::from_slice(&serde_json::to_vec(&actual).unwrap()).unwrap();
        assert_eq!(decoded, previous);
        assert_eq!(wire_code(&actual), rule.wire_code);
        let changed = rule
            .situation
            .error_with(&PublicMessage::Curated("messaggio alternativo"));
        assert_eq!(changed.situazione, Some(rule.situation));
        assert_eq!(wire_code(&changed), rule.wire_code);
    }
}

#[test]
fn encoding_identity_cannot_be_forged_by_a_message() {
    let mut actual = Situation::DbfEncodingUndecidable.error();
    actual.message = "testo diverso".to_owned();
    assert_eq!(wire_code(&actual), "DBF_ENCODING_REQUIRED");
    let explicit = PlenoraIoError::redatto(
        IoErrorCode::Format,
        ErrorCategory::DataMapping,
        ErrorPhase::Read,
        RemoteEffect::None,
        RetryDisposition::Never,
        &PublicMessage::Curated(Situation::DbfEncodingUndecidable.rule().message),
    );
    assert_eq!(wire_code(&explicit), "FORMAT_ERROR");
    assert_eq!(wire_code(&actual.during(ErrorPhase::Write)), "FORMAT_ERROR");
}

#[test]
fn explicit_errors_keep_every_category_and_code_projection() {
    use ErrorCategory as C;
    use IoErrorCode as I;
    let categories = [
        C::InvalidPlan,
        C::InvalidConfiguration,
        C::Schema,
        C::DataMapping,
        C::Crs,
        C::Unsupported,
        C::NotFound,
        C::Conflict,
        C::Authentication,
        C::Authorization,
        C::Timeout,
        C::Cancelled,
        C::ResourceLimit,
        C::Io,
        C::Protocol,
        C::Transient,
        C::Execution,
        C::Internal,
    ];
    for category in categories {
        for &code in I::TUTTI {
            let expected = match (category, code) {
                (C::InvalidConfiguration, _) => "CLI_USAGE",
                (C::Crs, I::Generic) => "CRS_CONFLICT",
                (C::NotFound, I::Io) => "SOURCE_NOT_FOUND",
                (C::NotFound, _) => "NO_LAYER",
                (C::Cancelled, _) => "CANCELLED",
                (C::Timeout, I::Cancelled) => "DEADLINE_EXCEEDED",
                (_, I::OutputExists) => "OUTPUT_EXISTS",
                (_, I::Unsupported | I::Capability) => "UNSUPPORTED",
                (_, I::CrsRequired) => "CRS_REQUIRED",
                (_, I::Crs) => "CRS_INVALID",
                (_, I::Contract | I::Schema) => "CONTRACT",
                (_, I::LimitExceeded) => "LIMIT_EXCEEDED",
                (_, I::ReaderBusy) => "READER_BUSY",
                (_, I::ProjectionUnsupported) => "PROJECTION_UNSUPPORTED",
                (_, I::CrsUnresolved) => "CRS_UNRESOLVED",
                _ => "FORMAT_ERROR",
            };
            let error = PlenoraIoError::redatto(
                code,
                category,
                ErrorPhase::Read,
                RemoteEffect::Partial,
                RetryDisposition::RequiresRecovery,
                &PublicMessage::Curated("errore esplicito"),
            );
            assert_eq!(wire_code(&error), expected, "{category:?}/{code:?}");
        }
    }
}

#[test]
fn quotas_preserve_typed_identity_and_wire_shape_in_every_phase() {
    for quota in crate::quota::QUOTAS {
        for &phase in quota.phases {
            let error = quota.quota.exceeded(phase);
            assert_eq!(
                error.situazione,
                Some(Situation::QuotaExceeded(quota.quota))
            );
            let old = PlenoraIoError::redatto(
                IoErrorCode::LimitExceeded,
                ErrorCategory::ResourceLimit,
                phase,
                RemoteEffect::None,
                RetryDisposition::Never,
                &PublicMessage::Curated(quota.message),
            );
            assert_eq!(
                serde_json::to_vec(&error).unwrap(),
                serde_json::to_vec(&old).unwrap()
            );
            assert_eq!(wire_code(&error), "LIMIT_EXCEEDED");
            let measured = quota.quota.exceeded_measured(phase, 42, 41);
            assert_eq!(measured.situazione, error.situazione);
            assert_eq!(measured.phase, phase);
            assert_eq!(measured.quota_details.unwrap().quota, quota.name);
        }
    }
}

#[test]
fn quota_alias_uses_identity_and_preserves_error_context() {
    use crate::quota::Quota;
    let limits = crate::budget::PipelineLimits::default()
        .with_max_vertices(1)
        .with_max_wkb_components(2);
    let mut error = Quota::WkbComponents.exceeded(ErrorPhase::Read);
    error.message = "testo alternativo".to_owned();
    error.driver = Some("shp".to_owned());
    let translated = limits.quota_error(error, ErrorPhase::Write);
    assert_eq!(
        translated.situazione,
        Some(Situation::QuotaExceeded(Quota::Vertices))
    );
    assert_eq!(translated.message, Quota::Vertices.rule().message);
    assert_eq!(translated.phase, ErrorPhase::Write);
    assert_eq!(translated.driver.as_deref(), Some("shp"));
}
