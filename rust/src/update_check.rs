//! User-initiated lookup of published Windows packages. Never use download
//! URLs from JSON or send a world path, token, cookie or client identifier.
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use windows::{
    Foundation::Uri,
    Storage::Streams::DataReader,
    Web::Http::{
        Filters::{
            HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior,
            HttpCookieUsageBehavior,
        },
        HttpClient, HttpCompletionOption, HttpStatusCode,
    },
    core::h,
};

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
}

fn available(body: &[u8], current: &str) -> Result<Option<Version>> {
    let current = Version::parse(current)?;
    let releases: Vec<Release> = serde_json::from_slice(body)?;
    let newest = releases
        .into_iter()
        .filter_map(|r| {
            if r.draft
                || r.tag_name.len() > 48
                || !r.assets.iter().any(|asset| {
                    asset.name == "MCA-Selector-Windows-x64.zip" && asset.state == "uploaded"
                })
            {
                return None;
            }
            let v = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            if current.pre.is_empty() && (r.prerelease || !v.pre.is_empty()) {
                return None;
            }
            Some(v)
        })
        .max_by(Version::cmp_precedence)
        .context("No published Windows packages")?;
    Ok(newest.cmp_precedence(&current).is_gt().then_some(newest))
}

async fn fetch(client: &HttpClient) -> Result<Option<Version>> {
    const LIMIT: u32 = 1 << 20;
    let uri = Uri::CreateUri(h!(
        "https://api.github.com/repos/vetoul/mca-selector-rust/releases?per_page=20"
    ))?;
    let request = client.GetWithOptionAsync(&uri, HttpCompletionOption::ResponseHeadersRead)?;
    let response = request.await?;
    ensure!(
        response.StatusCode()? == HttpStatusCode::Ok,
        "Release list unavailable"
    );
    let read_stream = response.Content()?.ReadAsInputStreamAsync()?;
    let reader = DataReader::CreateDataReader(&read_stream.await?)?;
    let n = reader.LoadAsync(LIMIT + 1)?.await?;
    ensure!(n <= LIMIT, "Oversized release list");
    let mut bytes = vec![0; n as usize];
    reader.ReadBytes(&mut bytes)?;
    available(&bytes, env!("CARGO_PKG_VERSION"))
}

pub(super) async fn check(deadline: impl Future<Output = ()>) -> Result<Option<Version>> {
    let filter = HttpBaseProtocolFilter::new()?;
    filter.SetAllowUI(false)?;
    filter.SetAllowAutoRedirect(false)?;
    filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies)?;
    filter
        .CacheControl()?
        .SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
    filter
        .CacheControl()?
        .SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
    let client = HttpClient::Create(&filter)?;
    ensure!(
        client
            .DefaultRequestHeaders()?
            .TryAppendWithoutValidation(h!("User-Agent"), h!("MCA-Selector"))?,
        "Cannot identify application"
    );
    let result = futures_lite::future::or(fetch(&client), async {
        deadline.await;
        anyhow::bail!("Update check timed out")
    })
    .await;
    let _ = client.Close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compare_versions_within_the_current_channel() -> Result<()> {
        let release = |tag: &str| {
            json!({
                "tag_name":tag, "draft":false, "prerelease":tag.contains('-'),
                "assets":[{"name":"MCA-Selector-Windows-x64.zip","state":"uploaded"}]
            })
        };
        let mut draft = release("v4.0.0");
        draft["draft"] = json!(true);
        let mut incomplete = release("v3.0.0");
        incomplete["assets"][0]["state"] = json!("new");
        let mut wrong = release("v5.0.0");
        wrong["assets"][0]["name"] = json!("other.zip");
        let body = serde_json::to_vec(&[
            draft,
            incomplete,
            wrong,
            release("v2.0.0-preview.10"),
            release("v2.0.0-preview.9"),
            release("v1.1.0"),
            release("v4.0.0/other"),
            release("nightly"),
        ])?;
        let newest = |v| available(&body, v).map(|found| found.map(|v| v.to_string()));
        assert_eq!(
            newest("2.0.0-preview.9")?.as_deref(),
            Some("2.0.0-preview.10")
        );
        assert_eq!(newest("1.0.0")?.as_deref(), Some("1.1.0"));
        assert_eq!(newest("1.1.0+local")?, None);
        assert_eq!(newest("2.0.0-preview.10")?, None);
        assert_eq!(newest("2.1.0")?, None);
        assert!(available(b"[]", "1.1.0").is_err());
        assert!(available(b"{}", "1.1.0").is_err());
        Ok(())
    }

    #[test]
    #[ignore = "makes a live, anonymous request to the project's release list"]
    fn live_release_check() -> Result<()> {
        let result = pollster::block_on(check(std::future::pending()))?;
        eprintln!("Newer Windows package: {result:?}");
        Ok(())
    }
}
