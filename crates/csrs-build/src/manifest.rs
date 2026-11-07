//! Reading plugin manifests (`[package.metadata.csrs]`, see `csrs_abi::manifest`).

use semver::{Version, VersionReq};

#[derive(Debug, Clone)]
pub struct Dependency {
    pub id: String,
    pub req: VersionReq,
    /// As written, for messages ("*" when none).
    pub req_text: String,
    pub optional: bool,
}

impl Dependency {
    pub fn matches(&self, version: &str) -> bool {
        self.req == VersionReq::STAR || Version::parse(version).is_ok_and(|v| self.req.matches(&v))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    /// Has a `[package.metadata.csrs]` table. Without one nothing is refused
    /// (plugins written before manifests existed).
    pub declared: bool,
    pub capabilities: Vec<String>,
    pub dependencies: Vec<Dependency>,
    /// Required csrs version, as written.
    pub csrs: Option<String>,
    pub version: String,
    pub authors: String,
    pub description: String,
    pub license: String,
    pub repository: String,
    /// Problems that don't stop the plugin (unknown capability names...).
    pub warnings: Vec<String>,
    /// How the library was built (empty for plugins built before this was recorded).
    pub build: Build,
}

pub use csrs_abi::manifest::Build;

fn parse_req(text: &str) -> Result<VersionReq, String> {
    VersionReq::parse(text.trim()).map_err(|e| format!("bad version requirement \"{text}\": {e}"))
}

impl Manifest {
    /// Parses a plugin's Cargo.toml. `key` is the plugin's own id.
    pub fn parse(key: &str, text: &str) -> Result<Manifest, String> {
        let doc: toml::Table = toml::from_str(text).map_err(|e| format!("invalid Cargo.toml: {e}"))?;
        let package = doc.get("package").and_then(|p| p.as_table());
        let text_of = |k: &str| package.and_then(|p| p.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut m = Manifest {
            authors: package
                .and_then(|p| p.get("authors"))
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
            version: text_of("version"),
            description: text_of("description"),
            license: text_of("license"),
            repository: text_of("repository"),
            ..Default::default()
        };
        let Some(csrs) = package.and_then(|p| p.get("metadata")).and_then(|m| m.get("csrs")) else { return Ok(m) };
        let csrs = csrs.as_table().ok_or("[package.metadata.csrs] must be a table")?;
        m.declared = true;
        for (k, v) in csrs {
            match k.as_str() {
                "csrs" => {
                    let req = v.as_str().ok_or("metadata.csrs.csrs must be a version requirement string")?;
                    parse_req(req)?;
                    m.csrs = Some(req.to_string());
                }
                "capabilities" => {
                    let list = v.as_array().ok_or("metadata.csrs.capabilities must be a list of names")?;
                    for c in list {
                        let c = c.as_str().ok_or("metadata.csrs.capabilities must be a list of names")?;
                        if csrs_abi::manifest::capability(c).is_none() {
                            let known: Vec<&str> = csrs_abi::manifest::CAPABILITIES.iter().map(|(n, _)| *n).collect();
                            m.warnings.push(format!("unknown capability '{c}' (this csrs knows: {})", known.join(", ")));
                        } else if !m.capabilities.iter().any(|x| x == c) {
                            m.capabilities.push(c.to_string());
                        }
                    }
                }
                "dependencies" => {
                    let deps = v.as_table().ok_or("[package.metadata.csrs.dependencies] must be a table")?;
                    for (id, spec) in deps {
                        if id == key {
                            return Err("a plugin cannot depend on itself".into());
                        }
                        let (req_text, optional) = match spec {
                            toml::Value::String(s) => (s.clone(), false),
                            toml::Value::Table(t) => {
                                let version = t.get("version").map(|v| v.as_str().ok_or(format!("dependency '{id}': version must be a string")));
                                let optional = t.get("optional").map(|v| v.as_bool().ok_or(format!("dependency '{id}': optional must be true or false")));
                                (version.transpose()?.unwrap_or("*").to_string(), optional.transpose()?.unwrap_or(false))
                            }
                            _ => return Err(format!("dependency '{id}' must be a version string or {{ version, optional }}")),
                        };
                        let req = parse_req(&req_text).map_err(|e| format!("dependency '{id}': {e}"))?;
                        m.dependencies.push(Dependency { id: id.clone(), req, req_text, optional });
                    }
                }
                other => m.warnings.push(format!("unknown key '{other}' in [package.metadata.csrs]")),
            }
        }
        Ok(m)
    }

    /// May this plugin use `capability`? A plugin without a csrs manifest may use everything.
    pub fn allows(&self, capability: &str) -> bool {
        !self.declared || self.capabilities.iter().any(|c| c == capability)
    }

    pub fn requires(&self, id: &str) -> bool {
        self.dependencies.iter().any(|d| d.id == id && !d.optional)
    }

    /// Does this csrs satisfy the plugin's `csrs` requirement?
    pub fn csrs_ok(&self) -> Result<(), String> {
        let Some(req) = &self.csrs else { return Ok(()) };
        let here = env!("CARGO_PKG_VERSION");
        let ok = parse_req(req).ok().zip(Version::parse(here).ok()).is_some_and(|(r, v)| r.matches(&v));
        if ok { Ok(()) } else { Err(format!("needs csrs {req}, this server runs csrs {here}")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[package]
name = "retakes"
version = "1.2.0"
authors = ["Jane", "Joe"]
description = "Retake rounds"
license = "MIT"

[package.metadata.csrs]
csrs = ">=0.1"
capabilities = ["entities", "convars", "entities", "teleport"]

[package.metadata.csrs.dependencies]
econ = "1"
match = { version = ">=1.0", optional = true }
any = { optional = false }
"#;

    #[test]
    fn parses_everything() {
        let m = Manifest::parse("retakes", FULL).unwrap();
        assert!(m.declared);
        assert_eq!(m.authors, "Jane, Joe");
        assert_eq!(m.license, "MIT");
        assert_eq!(m.capabilities, vec!["entities", "convars"]);
        assert_eq!(m.warnings.len(), 1, "{:?}", m.warnings);
        assert!(m.allows("entities") && !m.allows("kick"));
        assert!(m.requires("econ") && !m.requires("match") && m.requires("any"));
        let econ = &m.dependencies.iter().find(|d| d.id == "econ").unwrap();
        assert!(econ.matches("1.4.0") && !econ.matches("2.0.0") && !econ.matches("garbage"));
        let any = &m.dependencies.iter().find(|d| d.id == "any").unwrap();
        assert!(any.matches("garbage") && any.req_text == "*");
        assert!(m.csrs_ok().is_ok());
    }

    #[test]
    fn undeclared_allows_everything() {
        let m = Manifest::parse("x", "[package]\nversion = \"1.0.0\"\n").unwrap();
        assert!(!m.declared && m.allows("kick") && m.dependencies.is_empty());
    }

    #[test]
    fn rejects_bad_manifests() {
        let bad = |extra: &str| Manifest::parse("x", &format!("[package]\n[package.metadata.csrs]\n{extra}")).unwrap_err();
        assert!(bad("csrs = \"not a version\"").contains("bad version"));
        assert!(bad("[package.metadata.csrs.dependencies]\nx = \"1\"").contains("itself"));
        assert!(bad("[package.metadata.csrs.dependencies]\ny = 3").contains("version string"));
        assert!(bad("capabilities = \"kick\"").contains("list"));
        let m = Manifest::parse("x", "[package]\n[package.metadata.csrs]\ncsrs = \">=99\"").unwrap();
        assert!(m.csrs_ok().unwrap_err().contains("needs csrs >=99"));
    }
}
