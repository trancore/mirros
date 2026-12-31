use std::{fs, path::Path, ptr};

use mirrors_lan::Error;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

#[derive(Serialize, Deserialize)]
pub struct Authority {
    der: Vec<u8>,
    encrypted_key: Vec<u8>,
}

fn protect(data: &[u8], encrypt: bool) -> Result<Vec<u8>, Error> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let result = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let bytes = unsafe {
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let bytes = buffer.to_vec();
        buffer.fill(0);
        LocalFree(output.pbData.cast());
        bytes
    };
    Ok(bytes)
}

impl Authority {
    pub fn load(directory: &Path) -> Result<Self, Error> {
        fs::create_dir_all(directory)?;
        let path = directory.join("authority.json");
        match fs::read(&path) {
            Ok(data) => return Ok(serde_json::from_slice(&data)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let key = KeyPair::generate()?;
        let mut ca = CertificateParams::default();
        let now = OffsetDateTime::now_utc();
        ca.not_before = now - Duration::days(1);
        ca.not_after = now + Duration::days(3650);
        ca.distinguished_name
            .push(DnType::CommonName, "mirrors LAN CA");
        ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];

        let authority = Self {
            der: ca.self_signed(&key)?.der().to_vec(),
            encrypted_key: protect(&key.serialize_der(), true)?,
        };
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(temporary.as_file_mut(), &authority)?;
        temporary.as_file().sync_all()?;
        temporary.persist_noclobber(path)?;
        Ok(authority)
    }

    pub fn export(&self, path: &Path) -> Result<(), Error> {
        Ok(fs::write(path, &self.der)?)
    }

    pub fn issue(&self, ip: std::net::Ipv4Addr) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let ca_der = CertificateDer::from(self.der.as_slice());
        let key_der = PrivatePkcs8KeyDer::from(protect(&self.encrypted_key, false)?);
        let issuer = Issuer::from_ca_cert_der(&ca_der, KeyPair::try_from(&key_der)?)?;
        let mut params = CertificateParams::new(vec![ip.to_string()])?;
        let now = OffsetDateTime::now_utc();
        params.not_before = now - Duration::minutes(10);
        params.not_after = now + Duration::days(90);
        params
            .distinguished_name
            .push(DnType::CommonName, "mirrors LAN");
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate()?;
        Ok((
            params.signed_by(&key, &issuer)?.der().to_vec(),
            key.serialize_der(),
        ))
    }
}
