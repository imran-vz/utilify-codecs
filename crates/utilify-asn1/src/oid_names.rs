//! Built-in OID names for the spec-mode dumper.
//!
//! Authored for this crate from the defining documents; each group cites
//! its source. Names are the ASN.1 value references used in those
//! documents (for example `id-ce-subjectAltName`, `sha256WithRSAEncryption`).

/// (dotted OID, name).
pub static OID_NAMES: &[(&str, &str)] = &[
    // ITU-T X.520 / RFC 5280 Appendix A.1: attribute types (id-at = 2.5.4).
    ("2.5.4.0", "id-at-objectClass"),
    ("2.5.4.1", "id-at-aliasedEntryName"),
    ("2.5.4.2", "id-at-knowledgeInformation"),
    ("2.5.4.3", "id-at-commonName"),
    ("2.5.4.4", "id-at-surname"),
    ("2.5.4.5", "id-at-serialNumber"),
    ("2.5.4.6", "id-at-countryName"),
    ("2.5.4.7", "id-at-localityName"),
    ("2.5.4.8", "id-at-stateOrProvinceName"),
    ("2.5.4.9", "id-at-streetAddress"),
    ("2.5.4.10", "id-at-organizationName"),
    ("2.5.4.11", "id-at-organizationalUnitName"),
    ("2.5.4.12", "id-at-title"),
    ("2.5.4.13", "id-at-description"),
    ("2.5.4.14", "id-at-searchGuide"),
    ("2.5.4.15", "id-at-businessCategory"),
    ("2.5.4.16", "id-at-postalAddress"),
    ("2.5.4.17", "id-at-postalCode"),
    ("2.5.4.18", "id-at-postOfficeBox"),
    ("2.5.4.19", "id-at-physicalDeliveryOfficeName"),
    ("2.5.4.20", "id-at-telephoneNumber"),
    ("2.5.4.21", "id-at-telexNumber"),
    ("2.5.4.23", "id-at-facsimileTelephoneNumber"),
    ("2.5.4.24", "id-at-x121Address"),
    ("2.5.4.25", "id-at-internationalISDNNumber"),
    ("2.5.4.26", "id-at-registeredAddress"),
    ("2.5.4.27", "id-at-destinationIndicator"),
    ("2.5.4.28", "id-at-preferredDeliveryMethod"),
    ("2.5.4.31", "id-at-member"),
    ("2.5.4.32", "id-at-owner"),
    ("2.5.4.33", "id-at-roleOccupant"),
    ("2.5.4.34", "id-at-seeAlso"),
    ("2.5.4.35", "id-at-userPassword"),
    ("2.5.4.41", "id-at-name"),
    ("2.5.4.42", "id-at-givenName"),
    ("2.5.4.43", "id-at-initials"),
    ("2.5.4.44", "id-at-generationQualifier"),
    ("2.5.4.45", "id-at-uniqueIdentifier"),
    ("2.5.4.46", "id-at-dnQualifier"),
    ("2.5.4.49", "id-at-distinguishedName"),
    ("2.5.4.50", "id-at-uniqueMember"),
    ("2.5.4.51", "id-at-houseIdentifier"),
    ("2.5.4.65", "id-at-pseudonym"),
    ("2.5.4.72", "id-at-role"),
    ("2.5.4.97", "id-at-organizationIdentifier"),
    // RFC 4519 section 2 / RFC 5280 Appendix A.1 (COSINE).
    ("0.9.2342.19200300.100.1.1", "uid"),
    ("0.9.2342.19200300.100.1.25", "id-domainComponent"),
    // RFC 5280 4.2 and Appendix A.2: certificate extensions (id-ce = 2.5.29).
    ("2.5.29.9", "id-ce-subjectDirectoryAttributes"),
    ("2.5.29.14", "id-ce-subjectKeyIdentifier"),
    ("2.5.29.15", "id-ce-keyUsage"),
    ("2.5.29.16", "id-ce-privateKeyUsagePeriod"),
    ("2.5.29.17", "id-ce-subjectAltName"),
    ("2.5.29.18", "id-ce-issuerAltName"),
    ("2.5.29.19", "id-ce-basicConstraints"),
    ("2.5.29.20", "id-ce-cRLNumber"),
    ("2.5.29.21", "id-ce-cRLReasons"),
    ("2.5.29.23", "id-ce-holdInstructionCode"),
    ("2.5.29.24", "id-ce-invalidityDate"),
    ("2.5.29.27", "id-ce-deltaCRLIndicator"),
    ("2.5.29.28", "id-ce-issuingDistributionPoint"),
    ("2.5.29.29", "id-ce-certificateIssuer"),
    ("2.5.29.30", "id-ce-nameConstraints"),
    ("2.5.29.31", "id-ce-cRLDistributionPoints"),
    ("2.5.29.32", "id-ce-certificatePolicies"),
    ("2.5.29.32.0", "anyPolicy"),
    ("2.5.29.33", "id-ce-policyMappings"),
    ("2.5.29.35", "id-ce-authorityKeyIdentifier"),
    ("2.5.29.36", "id-ce-policyConstraints"),
    ("2.5.29.37", "id-ce-extKeyUsage"),
    ("2.5.29.37.0", "anyExtendedKeyUsage"),
    ("2.5.29.46", "id-ce-freshestCRL"),
    ("2.5.29.54", "id-ce-inhibitAnyPolicy"),
    // RFC 5280 Appendix A.1: PKIX arcs (id-pkix = 1.3.6.1.5.5.7); also RFC 3739
    // (qcStatements), RFC 3779 (IP and AS resources), RFC 3709 (logotype),
    // RFC 7633 (tlsfeature) and RFC 4945 (ipsecIKE).
    ("1.3.6.1.5.5.7.1.1", "id-pe-authorityInfoAccess"),
    ("1.3.6.1.5.5.7.1.3", "id-pe-qcStatements"),
    ("1.3.6.1.5.5.7.1.7", "id-pe-ipAddrBlocks"),
    ("1.3.6.1.5.5.7.1.8", "id-pe-autonomousSysIds"),
    ("1.3.6.1.5.5.7.1.11", "id-pe-subjectInfoAccess"),
    ("1.3.6.1.5.5.7.1.12", "id-pe-logotype"),
    ("1.3.6.1.5.5.7.1.24", "id-pe-tlsfeature"),
    ("1.3.6.1.5.5.7.2.1", "id-qt-cps"),
    ("1.3.6.1.5.5.7.2.2", "id-qt-unotice"),
    ("1.3.6.1.5.5.7.3.1", "id-kp-serverAuth"),
    ("1.3.6.1.5.5.7.3.2", "id-kp-clientAuth"),
    ("1.3.6.1.5.5.7.3.3", "id-kp-codeSigning"),
    ("1.3.6.1.5.5.7.3.4", "id-kp-emailProtection"),
    ("1.3.6.1.5.5.7.3.8", "id-kp-timeStamping"),
    ("1.3.6.1.5.5.7.3.9", "id-kp-OCSPSigning"),
    ("1.3.6.1.5.5.7.3.17", "id-kp-ipsecIKE"),
    ("1.3.6.1.5.5.7.48.1", "id-ad-ocsp"),
    ("1.3.6.1.5.5.7.48.2", "id-ad-caIssuers"),
    ("1.3.6.1.5.5.7.48.3", "id-ad-timeStamping"),
    ("1.3.6.1.5.5.7.48.5", "id-ad-caRepository"),
    // RFC 6960 4.4: OCSP.
    ("1.3.6.1.5.5.7.48.1.1", "id-pkix-ocsp-basic"),
    ("1.3.6.1.5.5.7.48.1.2", "id-pkix-ocsp-nonce"),
    ("1.3.6.1.5.5.7.48.1.5", "id-pkix-ocsp-nocheck"),
    // RFC 6962 3.1 / 3.3: Certificate Transparency (descriptive names; the RFC
    // gives only the OIDs).
    (
        "1.3.6.1.4.1.11129.2.4.2",
        "id-ct-signedCertificateTimestampList",
    ),
    ("1.3.6.1.4.1.11129.2.4.3", "id-ct-precertPoison"),
    // CA/Browser Forum Baseline Requirements 7.1.6.1: reserved policy OIDs.
    ("2.23.140.1.1", "ev-guidelines"),
    ("2.23.140.1.2.1", "domain-validated"),
    ("2.23.140.1.2.2", "organization-validated"),
    ("2.23.140.1.2.3", "individual-validated"),
    // RFC 8017 Appendix C: PKCS #1 (pkcs-1 = 1.2.840.113549.1.1).
    ("1.2.840.113549.1.1.1", "rsaEncryption"),
    ("1.2.840.113549.1.1.2", "md2WithRSAEncryption"),
    ("1.2.840.113549.1.1.4", "md5WithRSAEncryption"),
    ("1.2.840.113549.1.1.5", "sha1WithRSAEncryption"),
    ("1.2.840.113549.1.1.7", "id-RSAES-OAEP"),
    ("1.2.840.113549.1.1.8", "id-mgf1"),
    ("1.2.840.113549.1.1.9", "id-pSpecified"),
    ("1.2.840.113549.1.1.10", "id-RSASSA-PSS"),
    ("1.2.840.113549.1.1.11", "sha256WithRSAEncryption"),
    ("1.2.840.113549.1.1.12", "sha384WithRSAEncryption"),
    ("1.2.840.113549.1.1.13", "sha512WithRSAEncryption"),
    ("1.2.840.113549.1.1.14", "sha224WithRSAEncryption"),
    ("1.2.840.113549.1.1.15", "sha512-224WithRSAEncryption"),
    ("1.2.840.113549.1.1.16", "sha512-256WithRSAEncryption"),
    // RFC 8017 Appendix B.1 / RFC 8018 Appendix B.1: digests and HMACs.
    ("1.2.840.113549.2.2", "id-md2"),
    ("1.2.840.113549.2.5", "id-md5"),
    ("1.2.840.113549.2.7", "id-hmacWithSHA1"),
    ("1.2.840.113549.2.8", "id-hmacWithSHA224"),
    ("1.2.840.113549.2.9", "id-hmacWithSHA256"),
    ("1.2.840.113549.2.10", "id-hmacWithSHA384"),
    ("1.2.840.113549.2.11", "id-hmacWithSHA512"),
    ("1.2.840.113549.2.12", "id-hmacWithSHA512-224"),
    ("1.2.840.113549.2.13", "id-hmacWithSHA512-256"),
    // RFC 8018 Appendix C: PKCS #5 (pkcs-5 = 1.2.840.113549.1.5).
    ("1.2.840.113549.1.5.1", "pbeWithMD2AndDES-CBC"),
    ("1.2.840.113549.1.5.3", "pbeWithMD5AndDES-CBC"),
    ("1.2.840.113549.1.5.10", "pbeWithSHA1AndDES-CBC"),
    ("1.2.840.113549.1.5.12", "id-PBKDF2"),
    ("1.2.840.113549.1.5.13", "id-PBES2"),
    ("1.2.840.113549.1.5.14", "id-PBMAC1"),
    ("1.2.840.113549.3.2", "rc2CBC"),
    ("1.2.840.113549.3.7", "des-EDE3-CBC"),
    ("1.3.14.3.2.7", "desCBC"),
    // RFC 5652 sections 4-8 and 11: CMS content types and attributes.
    ("1.2.840.113549.1.7.1", "id-data"),
    ("1.2.840.113549.1.7.2", "id-signedData"),
    ("1.2.840.113549.1.7.3", "id-envelopedData"),
    ("1.2.840.113549.1.7.5", "id-digestedData"),
    ("1.2.840.113549.1.7.6", "id-encryptedData"),
    ("1.2.840.113549.1.9.16.1.2", "id-ct-authData"),
    ("1.2.840.113549.1.9.16.1.4", "id-ct-TSTInfo"),
    ("1.2.840.113549.1.9.16.1.6", "id-ct-contentInfo"),
    ("1.2.840.113549.1.9.16.2.12", "id-aa-signingCertificate"),
    ("1.2.840.113549.1.9.16.2.14", "id-aa-timeStampToken"),
    ("1.2.840.113549.1.9.16.2.47", "id-aa-signingCertificateV2"),
    // RFC 2985 Appendix A: PKCS #9 attributes (pkcs-9 = 1.2.840.113549.1.9).
    ("1.2.840.113549.1.9.1", "pkcs-9-at-emailAddress"),
    ("1.2.840.113549.1.9.2", "pkcs-9-at-unstructuredName"),
    ("1.2.840.113549.1.9.3", "pkcs-9-at-contentType"),
    ("1.2.840.113549.1.9.4", "pkcs-9-at-messageDigest"),
    ("1.2.840.113549.1.9.5", "pkcs-9-at-signingTime"),
    ("1.2.840.113549.1.9.6", "pkcs-9-at-counterSignature"),
    ("1.2.840.113549.1.9.7", "pkcs-9-at-challengePassword"),
    ("1.2.840.113549.1.9.8", "pkcs-9-at-unstructuredAddress"),
    (
        "1.2.840.113549.1.9.9",
        "pkcs-9-at-extendedCertificateAttributes",
    ),
    ("1.2.840.113549.1.9.13", "pkcs-9-at-signingDescription"),
    ("1.2.840.113549.1.9.14", "pkcs-9-at-extensionRequest"),
    ("1.2.840.113549.1.9.15", "pkcs-9-at-smimeCapabilities"),
    ("1.2.840.113549.1.9.20", "pkcs-9-at-friendlyName"),
    ("1.2.840.113549.1.9.21", "pkcs-9-at-localKeyId"),
    ("1.2.840.113549.1.9.22.1", "x509Certificate"),
    // RFC 7292 Appendix D: PKCS #12 (pkcs-12 = 1.2.840.113549.1.12).
    ("1.2.840.113549.1.12.1.1", "pbeWithSHAAnd128BitRC4"),
    ("1.2.840.113549.1.12.1.2", "pbeWithSHAAnd40BitRC4"),
    ("1.2.840.113549.1.12.1.3", "pbeWithSHAAnd3-KeyTripleDES-CBC"),
    ("1.2.840.113549.1.12.1.4", "pbeWithSHAAnd2-KeyTripleDES-CBC"),
    ("1.2.840.113549.1.12.1.5", "pbeWithSHAAnd128BitRC2-CBC"),
    ("1.2.840.113549.1.12.1.6", "pbewithSHAAnd40BitRC2-CBC"),
    ("1.2.840.113549.1.12.10.1.1", "keyBag"),
    ("1.2.840.113549.1.12.10.1.2", "pkcs8ShroudedKeyBag"),
    ("1.2.840.113549.1.12.10.1.3", "certBag"),
    ("1.2.840.113549.1.12.10.1.4", "crlBag"),
    ("1.2.840.113549.1.12.10.1.5", "secretBag"),
    ("1.2.840.113549.1.12.10.1.6", "safeContentsBag"),
    // RFC 3279 2.3 / RFC 5480 2.1.1 / RFC 5758 3: DSA, DH and EC keys and
    // signatures.
    ("1.2.840.10040.4.1", "id-dsa"),
    ("1.2.840.10040.4.3", "id-dsa-with-sha1"),
    ("1.2.840.10046.2.1", "dhpublicnumber"),
    ("1.2.840.10045.1.1", "prime-field"),
    ("1.2.840.10045.1.2", "characteristic-two-field"),
    ("1.2.840.10045.2.1", "id-ecPublicKey"),
    ("1.3.132.1.12", "id-ecDH"),
    ("1.3.132.1.13", "id-ecMQV"),
    ("1.2.840.10045.4.1", "ecdsa-with-SHA1"),
    ("1.2.840.10045.4.3.1", "ecdsa-with-SHA224"),
    ("1.2.840.10045.4.3.2", "ecdsa-with-SHA256"),
    ("1.2.840.10045.4.3.3", "ecdsa-with-SHA384"),
    ("1.2.840.10045.4.3.4", "ecdsa-with-SHA512"),
    ("2.16.840.1.101.3.4.3.1", "id-dsa-with-sha224"),
    ("2.16.840.1.101.3.4.3.2", "id-dsa-with-sha256"),
    // RFC 5480 2.1.1.1: named curves.
    ("1.2.840.10045.3.1.1", "secp192r1"),
    ("1.2.840.10045.3.1.7", "secp256r1"),
    ("1.3.132.0.1", "sect163k1"),
    ("1.3.132.0.15", "sect163r2"),
    ("1.3.132.0.16", "sect283k1"),
    ("1.3.132.0.17", "sect283r1"),
    ("1.3.132.0.26", "sect233k1"),
    ("1.3.132.0.27", "sect233r1"),
    ("1.3.132.0.33", "secp224r1"),
    ("1.3.132.0.34", "secp384r1"),
    ("1.3.132.0.35", "secp521r1"),
    ("1.3.132.0.36", "sect409k1"),
    ("1.3.132.0.37", "sect409r1"),
    ("1.3.132.0.38", "sect571k1"),
    ("1.3.132.0.39", "sect571r1"),
    // SEC 2 (v2) A.2.1: the Koblitz curve used by many blockchains.
    ("1.3.132.0.10", "secp256k1"),
    // RFC 8410 3: Curve25519 and Curve448.
    ("1.3.101.110", "id-X25519"),
    ("1.3.101.111", "id-X448"),
    ("1.3.101.112", "id-Ed25519"),
    ("1.3.101.113", "id-Ed448"),
    // RFC 3279 2.1.3 / RFC 5754 2 / RFC 8702 2: hash functions.
    ("1.3.14.3.2.26", "id-sha1"),
    ("2.16.840.1.101.3.4.2.1", "id-sha256"),
    ("2.16.840.1.101.3.4.2.2", "id-sha384"),
    ("2.16.840.1.101.3.4.2.3", "id-sha512"),
    ("2.16.840.1.101.3.4.2.4", "id-sha224"),
    ("2.16.840.1.101.3.4.2.5", "id-sha512-224"),
    ("2.16.840.1.101.3.4.2.6", "id-sha512-256"),
    ("2.16.840.1.101.3.4.2.7", "id-sha3-224"),
    ("2.16.840.1.101.3.4.2.8", "id-sha3-256"),
    ("2.16.840.1.101.3.4.2.9", "id-sha3-384"),
    ("2.16.840.1.101.3.4.2.10", "id-sha3-512"),
    ("2.16.840.1.101.3.4.2.11", "id-shake128"),
    ("2.16.840.1.101.3.4.2.12", "id-shake256"),
    // RFC 3565 4.1 / RFC 5084 3 / RFC 3394 3: AES.
    ("2.16.840.1.101.3.4.1.2", "id-aes128-CBC"),
    ("2.16.840.1.101.3.4.1.5", "id-aes128-wrap"),
    ("2.16.840.1.101.3.4.1.6", "id-aes128-GCM"),
    ("2.16.840.1.101.3.4.1.7", "id-aes128-CCM"),
    ("2.16.840.1.101.3.4.1.22", "id-aes192-CBC"),
    ("2.16.840.1.101.3.4.1.25", "id-aes192-wrap"),
    ("2.16.840.1.101.3.4.1.26", "id-aes192-GCM"),
    ("2.16.840.1.101.3.4.1.27", "id-aes192-CCM"),
    ("2.16.840.1.101.3.4.1.42", "id-aes256-CBC"),
    ("2.16.840.1.101.3.4.1.45", "id-aes256-wrap"),
    ("2.16.840.1.101.3.4.1.46", "id-aes256-GCM"),
    ("2.16.840.1.101.3.4.1.47", "id-aes256-CCM"),
    // ITU-T X.690 12.2-12.4: the encoding rules themselves.
    ("2.1.1", "basic-encoding"),
    ("2.1.2.0", "canonical-encoding"),
    ("2.1.2.1", "distinguished-encoding"),
];

/// Look up the name of a dotted OID.
pub fn lookup(dotted: &str) -> Option<&'static str> {
    OID_NAMES
        .iter()
        .find(|(oid, _)| *oid == dotted)
        .map(|(_, name)| *name)
}

/// No OID in [`OID_NAMES`] has contents longer than this, so longer OIDs
/// are not looked up (a test checks the bound).
pub(crate) const MAX_CONTENTS_LEN: usize = 32;

#[cfg(test)]
mod tests {
    #[test]
    fn table_fits_contents_bound() {
        for (dotted, _) in super::OID_NAMES {
            let len = dotted
                .parse::<crate::Oid>()
                .ok()
                .map(|c| c.as_bytes().len());
            assert!(
                len.is_some_and(|n| n <= super::MAX_CONTENTS_LEN),
                "{dotted}"
            );
        }
    }
}
