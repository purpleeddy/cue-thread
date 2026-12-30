//! Streaming HTTPS with explicit range validation and bounded staging.
//! A completed stage is still untrusted until a foreground install verifies it.
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, Instant},
};

use ureq::{Agent, tls::TlsConfig};

use super::{
    CHUNK, Error, Result, STAGE_RESERVE, Store, catalog::Entry, check, files, inventory::Sizes,
};

const NETWORK: &str = "모델 서버에 연결할 수 없습니다. 인터넷 연결을 확인하고 다시 시도하세요.";
const CERTIFICATE: &str =
    "모델 서버의 인증서를 확인하지 못했습니다. 기기의 날짜와 네트워크 설정을 확인하세요.";
const UNSAFE_URL: &str = "안전하지 않은 다운로드 주소입니다.";
const INTERRUPTED: &str = "다운로드가 중단되었습니다. 다시 시도하세요.";
const TIMEOUT: Option<Duration> = Some(Duration::from_secs(45));

pub(super) struct Response {
    pub status: u16,
    pub range: Option<String>,
    pub body: Box<dyn Read>,
}

pub(super) trait Downloader {
    fn request(&self, url: &str, offset: u64) -> Result<Response>;
}

pub(super) struct Https(Agent);

impl Https {
    fn tls() -> TlsConfig {
        TlsConfig::builder()
            .unversioned_rustls_crypto_provider(
                rustls::ClientConfig::builder().crypto_provider().clone(),
            )
            .build()
    }

    pub fn new() -> Self {
        let agent = Agent::config_builder()
            .tls_config(Self::tls())
            .https_only(true)
            .proxy(None)
            .user_agent("CueThread-Installer/2")
            .timeout_resolve(TIMEOUT)
            .timeout_connect(TIMEOUT)
            .timeout_recv_response(TIMEOUT)
            .timeout_per_read(TIMEOUT)
            .timeout_per_write(TIMEOUT)
            .build()
            .new_agent();
        Self(agent)
    }

    pub(super) fn approved_catalog(limit: u64) -> Result<Vec<u8>> {
        const URL: &str = "https://raw.githubusercontent.com/purpleeddy/cue-thread/main/support/approved-models-v1.json";
        let client = Agent::config_builder()
            .tls_config(Self::tls())
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .user_agent("CueThread-Catalog/1")
            .build()
            .new_agent();
        let response = client.get(URL).call().map_err(http_error)?;
        check(response.status().as_u16() == 200, NETWORK)?;
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(limit)
            .read_to_end(&mut body)?;
        check((body.len() as u64) < limit, NETWORK)?;
        Ok(body)
    }
}

fn http_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::StatusCode(404) => {
            "서버에서 이 모델 버전을 찾지 못했습니다. 다른 모델을 선택하세요.".into()
        }
        ureq::Error::StatusCode(416) => {
            "이어받기 위치를 확인할 수 없습니다. 다운로드를 취소한 뒤 다시 설치하세요.".into()
        }
        ureq::Error::StatusCode(code) => Error::Message(format!(
            "모델 서버가 요청을 처리하지 못했습니다(HTTP {code}). 잠시 후 다시 시도하세요."
        )),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => CERTIFICATE.into(),
        ureq::Error::Io(e) if e.get_ref().is_some_and(|inner| inner.is::<rustls::Error>()) => {
            CERTIFICATE.into()
        }
        ureq::Error::RequireHttpsOnly(_) => UNSAFE_URL.into(),
        _ => NETWORK.into(),
    }
}

impl Downloader for Https {
    fn request(&self, url: &str, offset: u64) -> Result<Response> {
        check(url.starts_with("https://"), UNSAFE_URL)?;
        let mut request = self.0.get(url).header("Accept-Encoding", "identity");
        if offset > 0 {
            request = request.header("Range", format!("bytes={offset}-"));
        }
        let response = request.call().map_err(http_error)?;
        let range = response
            .headers()
            .get("Content-Range")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        Ok(Response {
            status: response.status().as_u16(),
            range,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

pub(super) struct Meter {
    total: u64,
    done: u64,
    previous: u64,
    started: Instant,
}

impl Meter {
    pub fn new(sizes: &Sizes) -> Self {
        Self {
            total: sizes.download + sizes.partial,
            done: sizes.partial,
            previous: sizes.partial,
            started: Instant::now(),
        }
    }

    fn report(&self, store: &Store<'_>, additional: u64) -> Result<()> {
        let received = self.done + additional;
        let elapsed = self.started.elapsed().as_secs_f64();
        let speed = if elapsed >= 0.25 {
            ((received - self.previous) as f64 / elapsed) as u64
        } else {
            0
        };
        store.progress(
            "downloading",
            "모델 다운로드 중",
            received,
            self.total,
            speed,
        )
    }
}

impl Store<'_> {
    pub(super) fn download(
        &self,
        path: &Path,
        entry: &Entry,
        profile: &super::Profile,
        stage: bool,
        meter: &mut Meter,
    ) -> Result<Option<files::Info>> {
        let mut offset = files::size(path)?;
        if offset > entry.size {
            files::unlink(path)?;
            offset = 0;
        }
        meter.report(self, 0)?;
        if offset < entry.size {
            let client = self.context.downloader.ok_or(UNSAFE_URL)?;
            check(profile.can_fetch(), super::INVALID)?;
            let mut response = client.request(&entry.url, offset)?;
            match response.status {
                206 => {
                    let range = format!("bytes {offset}-{}/{}", entry.size - 1, entry.size);
                    check(
                        response.range.as_ref() == Some(&range),
                        "이어받기 위치가 다릅니다. 다운로드를 취소하고 다시 시도하세요.",
                    )?;
                }
                200 => {
                    // A server without Range support restarted this file.
                    // Drop its resumed bytes from both counters before writing.
                    meter.done = meter.done.checked_sub(offset).ok_or(INTERRUPTED)?;
                    meter.previous = meter.previous.checked_sub(offset).ok_or(INTERRUPTED)?;
                    offset = 0;
                    meter.report(self, 0)?;
                }
                _ => return Err("모델 서버 응답을 확인하세요.".into()),
            }
            let mut out = files::writer(path, false)?;
            if offset == 0 {
                out.set_len(0)?;
            } else {
                check(out.seek(SeekFrom::End(0))? == offset, INTERRUPTED)?;
            }
            let mut count = offset;
            let mut block = vec![0; CHUNK];
            let mut next_report = offset + CHUNK as u64;
            let mut space_check = 0;
            loop {
                let n = match response.body.read(&mut block) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(NETWORK.into()),
                };
                count += n as u64;
                check(
                    count <= entry.size,
                    "모델 크기가 예상보다 큽니다. 다운로드를 취소하고 다시 시도하세요.",
                )?;
                if stage && count >= space_check {
                    check(
                        (self.context.free)(self.root)? > STAGE_RESERVE,
                        "저장 공간을 확보한 뒤 이어받으세요.",
                    )?;
                    space_check = count + 16 * CHUNK as u64;
                }
                out.write_all(&block[..n])?;
                if count >= next_report || count == entry.size {
                    meter.report(self, count - offset)?;
                    next_report = count + CHUNK as u64;
                }
            }
            out.sync_all()?;
            check(count == entry.size, INTERRUPTED)?;
        }
        meter.done += entry.size - offset;
        if stage {
            return Ok(None);
        }
        self.verifying("다운로드한 파일 확인 중")?;
        match files::verify_file(path, entry) {
            Ok(info) => Ok(Some(info)),
            Err(error @ (Error::Size | Error::Hash)) => {
                files::unlink(path)?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumed_https_requests_send_only_the_requested_range_without_credentials() {
        use ureq::{Body, SendBody, http, middleware::MiddlewareNext};
        fn capture(
            request: http::Request<SendBody>,
            _next: MiddlewareNext,
        ) -> std::result::Result<http::Response<Body>, ureq::Error> {
            assert_eq!(request.method(), "GET");
            assert_eq!(request.headers()["Accept-Encoding"], "identity");
            assert_eq!(request.headers()["Range"], "bytes=2-");
            for key in ["Cookie", "Authorization", "Proxy-Authorization"] {
                assert!(!request.headers().contains_key(key));
            }
            Ok(http::Response::builder()
                .status(206)
                .header("Content-Range", "bytes 2-6/7")
                .body(Body::builder().data("eaker"))?)
        }
        let agent = Agent::config_builder()
            .middleware(capture)
            .build()
            .new_agent();
        let mut response = Https(agent)
            .request("https://example.invalid/file", 2)
            .unwrap();
        assert_eq!(response.status, 206);
        assert_eq!(response.range.as_deref(), Some("bytes 2-6/7"));
        let mut payload = Vec::new();
        response.body.read_to_end(&mut payload).unwrap();
        assert_eq!(payload, b"eaker");
    }

    #[test]
    fn https_only_without_proxies_or_private_error_details() {
        let client = Https::new();
        assert!(client.0.config().https_only());
        assert!(client.0.config().proxy().is_none());
        assert!(client.request("http://example.invalid", 0).is_err());
        for (error, hint) in [
            (ureq::Error::Tls("private"), "인증서"),
            (ureq::Error::RequireHttpsOnly("private".into()), "안전"),
            (ureq::Error::Io(io::Error::other("private")), "인터넷"),
            (ureq::Error::StatusCode(404), "버전"),
            (ureq::Error::StatusCode(416), "이어받기"),
            (ureq::Error::StatusCode(503), "503"),
        ] {
            let message = http_error(error).message();
            assert!(message.contains(hint) && !message.contains("private"));
        }
    }
}
