use crate::util::cmd;
use anyhow::{Context, Result, bail};
use std::{fs, path::Path, process::Command, time::Duration};

const QUERY_LIMIT: Duration = Duration::from_secs(90);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy)]
enum Transfer {
    Query,
    Download,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn ok(self, what: &str) -> Result<Response> {
        if !(200..300).contains(&self.status) {
            let body = String::from_utf8_lossy(&self.body);
            bail!(
                "{what} answered {}: {}",
                self.status,
                crate::util::style::clean(body.trim())
            );
        }
        Ok(self)
    }
}

pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<String>,
    pub body: Option<&'a [u8]>,
}

pub trait Http: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response>;
}

pub struct Curl;

fn quoted(text: &str) -> Result<String> {
    if text.contains(['\n', '\r']) {
        bail!("a request can't hold a line break");
    }
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

pub fn get(url: &str) -> Result<Vec<u8>> {
    fetch(url, &[], Transfer::Query)
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    fetch(url, &[], Transfer::Download)
}

pub fn download_with(url: &str, headers: &[String]) -> Result<Vec<u8>> {
    fetch(url, headers, Transfer::Download)
}

pub fn download_to(url: &str, headers: &[String], dest: &Path) -> Result<()> {
    let mut config = vec![
        format!("url = {}", quoted(url)?),
        "request = \"GET\"".to_owned(),
        format!("output = {}", quoted(&dest.to_string_lossy())?),
        "write-out = \"%{http_code}\"".to_owned(),
        "silent".to_owned(),
        "show-error".to_owned(),
        format!("max-time = {}", DOWNLOAD_LIMIT.as_secs()),
        "location".to_owned(),
    ];
    for header in headers {
        config.push(format!("header = {}", quoted(header)?));
    }
    let text = config.join("\n") + "\n";
    let args = ["--config", "-"];
    let mut command = Command::new("curl");
    command.args(args);
    let out = cmd::output_with_input(command, "curl", &args, text.as_bytes())
        .with_context(|| format!("reaching {url}"))?;
    let status: u16 = String::from_utf8(out)?
        .trim()
        .parse()
        .context("curl printed no status")?;
    if !(200..300).contains(&status) {
        let mut snippet = vec![0u8; 512];
        let body = fs::File::open(dest)
            .and_then(|mut f| {
                use std::io::Read;
                let n = f.read(&mut snippet)?;
                Ok(String::from_utf8_lossy(&snippet[..n]).into_owned())
            })
            .unwrap_or_default();
        bail!(
            "{url} answered {status}: {}",
            crate::util::style::clean(body.trim())
        );
    }
    Ok(())
}

fn fetch(url: &str, headers: &[String], transfer: Transfer) -> Result<Vec<u8>> {
    let request = Request {
        method: "GET",
        url,
        headers: headers.to_vec(),
        body: None,
    };
    Ok(Curl.send_as(&request, transfer)?.ok(url)?.body)
}

impl Http for Curl {
    fn send(&self, request: &Request) -> Result<Response> {
        self.send_as(request, Transfer::Query)
    }
}

impl Curl {
    fn send_as(&self, request: &Request, transfer: Transfer) -> Result<Response> {
        let dir = tempfile::TempDir::new()?;
        let (head, body, input) = (
            dir.path().join("head"),
            dir.path().join("body"),
            dir.path().join("input"),
        );
        let mut config = vec![
            format!("url = {}", quoted(request.url)?),
            format!("request = {}", quoted(request.method)?),
            format!("dump-header = {}", quoted(&head.to_string_lossy())?),
            format!("output = {}", quoted(&body.to_string_lossy())?),
            "write-out = \"%{http_code}\"".to_owned(),
            "silent".to_owned(),
            "show-error".to_owned(),
        ];
        match transfer {
            Transfer::Query => config.push(format!("max-time = {}", QUERY_LIMIT.as_secs())),
            Transfer::Download => {
                config.push(format!("max-time = {}", DOWNLOAD_LIMIT.as_secs()));
                config.push("location".to_owned());
            }
        }
        if request.method == "HEAD" {
            config.push("head".to_owned());
        }
        for header in &request.headers {
            config.push(format!("header = {}", quoted(header)?));
        }
        if let Some(bytes) = request.body {
            fs::write(&input, bytes)?;
            config.push(format!(
                "data-binary = {}",
                quoted(&format!("@{}", input.display()))?
            ));
        }
        let text = config.join("\n") + "\n";
        let args = ["--config", "-"];
        let mut command = Command::new("curl");
        command.args(args);
        let out = cmd::output_with_input(command, "curl", &args, text.as_bytes())
            .with_context(|| format!("reaching {}", request.url))?;
        let status: u16 = String::from_utf8(out)?
            .trim()
            .parse()
            .context("curl printed no status")?;
        let headers = fs::read_to_string(&head)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            .collect();
        let body = crate::util::file::if_found(fs::read(&body))?.unwrap_or_default();
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}
