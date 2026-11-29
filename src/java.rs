//! Busca los `cacerts` de los Java instalados (JAVA_HOME, carpetas habituales
//! de cada sistema, SDKMAN, IntelliJ, Gradle…).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Nombre para el menú: carpeta del JDK y versión.
    pub label: String,
    pub path: PathBuf,
    /// Otros JDK que usan el mismo archivo (enlaces, p. ej. Debian/Ubuntu).
    pub shared: Vec<String>,
    /// Carpeta del JDK/JRE (`None` para el cacerts del sistema sin JDK).
    pub home: Option<PathBuf>,
    /// El `cacerts` del JDK es un enlace a `path` (se guarda dónde estaba el enlace).
    pub link: Option<PathBuf>,
}

/// Lo que dice el inspector de un Java: archivo `release`, carpeta y su `cacerts`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// `JAVA_VERSION` («21.0.5», «1.8.0_412»).
    pub version: Option<String>,
    /// `IMPLEMENTOR` («Eclipse Adoptium», «Oracle Corporation»…).
    pub vendor: Option<String>,
    /// `JAVA_VERSION_DATE` («2024-10-15»).
    pub released: Option<String>,
    /// `OS_ARCH` («x86_64», «aarch64»).
    pub arch: Option<String>,
    /// Trae compilador (`bin/javac`): JDK; si no, JRE.
    pub jdk: bool,
    /// Es la carpeta de JAVA_HOME.
    pub java_home: bool,
    /// El `java` del PATH es este.
    pub on_path: bool,
    /// Última modificación del `cacerts` (segundos desde 1970).
    pub cacerts_modified: Option<i64>,
    pub cacerts_size: Option<u64>,
}

impl Details {
    /// Versión principal: «1.8.0_412» → 8, «21.0.5» → 21.
    pub fn major(&self) -> Option<u32> {
        let v = self.version.as_deref()?;
        let mut it = v.split(['.', '_', '-', '+']);
        let first: u32 = it.next()?.parse().ok()?;
        if first == 1 { it.next()?.parse().ok() } else { Some(first) }
    }

    /// Versión con soporte largo (LTS).
    pub fn lts(&self) -> bool {
        self.major().is_some_and(|m| matches!(m, 8 | 11 | 17 | 21 | 25) || (m > 25 && (m - 25) % 4 == 0))
    }

    /// `JAVA_VERSION_DATE` en segundos desde 1970 (mediodía UTC).
    pub fn released_ts(&self) -> Option<i64> {
        let d = self.released.as_deref()?;
        let mut it = d.split('-').map(|x| x.parse::<i64>().ok());
        let (y, m, dd) = (it.next()??, it.next()??, it.next()??);
        // days_from_civil (Howard Hinnant).
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + dd - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some((era * 146_097 + doe - 719_468) * 86_400 + 43_200)
    }
}

/// Valor de una clave del archivo `release` (`CLAVE="valor"`).
fn release_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
}

/// Reúne los detalles (lee archivos pequeños: se puede llamar desde la interfaz, pero
/// mejor una vez por Java y guardarlos).
pub fn details(f: &Found) -> Details {
    let mut d = Details::default();
    if let Ok(m) = std::fs::metadata(&f.path) {
        d.cacerts_size = Some(m.len());
        d.cacerts_modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|x| x.as_secs() as i64);
    }
    let Some(home) = &f.home else { return d };
    if let Ok(text) = std::fs::read_to_string(home.join("release")) {
        d.version = release_value(&text, "JAVA_VERSION");
        d.vendor = release_value(&text, "IMPLEMENTOR");
        d.released = release_value(&text, "JAVA_VERSION_DATE");
        d.arch = release_value(&text, "OS_ARCH");
    }
    let exe = |n: &str| home.join("bin").join(if cfg!(windows) { format!("{n}.exe") } else { n.to_string() });
    d.jdk = exe("javac").is_file();
    let real_home = std::fs::canonicalize(home).unwrap_or(home.clone());
    let same = |p: &Path| std::fs::canonicalize(p).is_ok_and(|r| r == real_home);
    d.java_home = ["JAVA_HOME", "JDK_HOME"].iter().any(|v| std::env::var_os(v).is_some_and(|h| same(Path::new(&h))));
    // ¿El `java` del PATH es de este Java? (siguiendo enlaces como /usr/bin/java → alternatives → JDK).
    let name = if cfg!(windows) { "java.exe" } else { "java" };
    if let Some(java) = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|p| p.is_file())) {
        d.on_path = std::fs::canonicalize(&java).is_ok_and(|r| r.starts_with(&real_home));
    }
    d
}

/// `cacerts` dentro de un JDK/JRE (Java 9+: lib/security; Java 8: jre/lib/security).
fn in_home(home: &Path) -> Option<PathBuf> {
    ["lib/security/cacerts", "jre/lib/security/cacerts"].iter().map(|r| home.join(r)).find(|p| p.is_file())
}

/// Versión del archivo `release` del JDK (`JAVA_VERSION="21.0.5"`).
fn version(home: &Path) -> Option<String> {
    let s = std::fs::read_to_string(home.join("release")).ok()?;
    let l = s.lines().find(|l| l.starts_with("JAVA_VERSION="))?;
    Some(l["JAVA_VERSION=".len()..].trim_matches('"').to_string())
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    v.sort();
    v
}

/// Carpetas donde buscar JDKs (cada hija puede ser un JDK).
fn roots() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let mut r = vec![
        home.join(".sdkman/candidates/java"),
        home.join(".jdks"),
        home.join(".gradle/jdks"),
        home.join(".asdf/installs/java"),
        home.join(".local/share/mise/installs/java"),
    ];
    if cfg!(target_os = "macos") {
        for base in [PathBuf::from("/Library/Java/JavaVirtualMachines"), home.join("Library/Java/JavaVirtualMachines")] {
            for c in children(&base) {
                r.push(c.join("Contents")); // …/X.jdk/Contents/Home
            }
        }
        r.push("/opt/homebrew/opt".into());
        r.push("/usr/local/opt".into());
    } else if cfg!(windows) {
        for pf in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(p) = std::env::var_os(pf).map(PathBuf::from) {
                for v in ["Java", "Eclipse Adoptium", "Eclipse Foundation", "Microsoft", "Zulu", "Amazon Corretto", "BellSoft", "Semeru", "AdoptOpenJDK", "RedHat"] {
                    r.push(p.join(v));
                }
            }
        }
    } else {
        r.extend(["/usr/lib/jvm", "/usr/java", "/opt", "/opt/java", "/usr/local"].map(PathBuf::from));
    }
    r
}

/// Todos los cacerts encontrados, sin repetir (por ruta real).
pub fn find() -> Vec<Found> {
    let mut homes: Vec<PathBuf> = Vec::new();
    for var in ["JAVA_HOME", "JDK_HOME"] {
        if let Some(h) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            homes.push(h.into());
        }
    }
    for root in roots() {
        for c in children(&root) {
            homes.push(c.join("Home")); // macOS (…/Contents/Home) y Homebrew (openjdk/libexec/…)
            homes.push(c.join("libexec/openjdk.jdk/Contents/Home"));
            homes.push(c);
        }
    }
    let mut out: Vec<Found> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut links: Vec<bool> = Vec::new();
    for h in homes {
        let Some(file) = in_home(&h) else { continue };
        let real = std::fs::canonicalize(&file).unwrap_or(file.clone());
        let name = h.components().rev().map(|c| c.as_os_str().to_string_lossy().into_owned()).find(|n| !["Home", "Contents", "jre"].contains(&n.as_str())).unwrap_or_default();
        let label = match version(&h) {
            Some(v) if !name.contains(&v) => format!("{name} ({v})"),
            _ => name,
        };
        let is_link = real != file;
        if let Some(i) = seen.iter().position(|s| *s == real) {
            let mut label = label;
            // El nombre principal es el del JDK que tiene el archivo de verdad (no un enlace).
            if !is_link && links[i] {
                std::mem::swap(&mut out[i].label, &mut label);
                out[i].home = Some(h.clone());
                out[i].link = None;
                links[i] = false;
            }
            if out[i].label != label && !out[i].shared.contains(&label) {
                out[i].shared.push(label);
            }
            continue;
        }
        links.push(is_link);
        seen.push(real.clone());
        // Si es un enlace (Debian: /etc/ssl/certs/java/cacerts), se muestra el archivo real.
        out.push(Found { label, path: real, shared: vec![], link: is_link.then_some(file), home: Some(h) });
    }
    // Linux: el cacerts del sistema aunque ningún JDK lo enlace.
    let system = PathBuf::from("/etc/ssl/certs/java/cacerts");
    if cfg!(target_os = "linux") && system.is_file() && !seen.iter().any(|s| *s == system) {
        out.push(Found { label: t!("Sistema (ca-certificates-java)").into(), path: system, shared: vec![], home: None, link: None });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versiones_y_fechas() {
        let d = Details { version: Some("1.8.0_412".into()), released: Some("1970-01-02".into()), ..Default::default() };
        assert_eq!(d.major(), Some(8));
        assert_eq!(d.released_ts(), Some(86_400 + 43_200));
        let d = Details { version: Some("23.0.1".into()), released: Some("2024-10-15".into()), ..Default::default() };
        assert!(!d.lts());
        assert_eq!(crate::cert::date(d.released_ts().unwrap()), "2024-10-15");
        assert_eq!(release_value("IMPLEMENTOR=\"Eclipse Adoptium\"\nX=1", "IMPLEMENTOR").as_deref(), Some("Eclipse Adoptium"));
    }

    #[test]
    fn finds_jdks_in_folder_and_dedupes_links() {
        let d = std::env::temp_dir().join(format!("keyutil-test-java-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = d.join(".jdks/temurin-21");
        std::fs::create_dir_all(a.join("lib/security")).unwrap();
        std::fs::write(a.join("lib/security/cacerts"), b"x").unwrap();
        std::fs::write(a.join("release"), "JAVA_VERSION=\"21.0.5\"\n").unwrap();
        let b = d.join(".jdks/jdk8");
        std::fs::create_dir_all(b.join("jre/lib/security")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(a.join("lib/security/cacerts"), b.join("jre/lib/security/cacerts")).unwrap();
        // SAFETY: prueba de un solo hilo para esta variable; ninguna otra prueba usa HOME.
        let old = std::env::var_os("HOME");
        unsafe { std::env::set_var("HOME", &d) };
        let found = find();
        match old {
            Some(o) => unsafe { std::env::set_var("HOME", o) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        let mine: Vec<_> = found.iter().filter(|f| f.path.starts_with(&d)).collect();
        assert_eq!(mine.len(), 1, "{found:?}");
        assert_eq!(mine[0].label, "temurin-21 (21.0.5)");
        let det = details(mine[0]);
        assert_eq!(det.version.as_deref(), Some("21.0.5"));
        assert_eq!(det.major(), Some(21));
        assert!(det.lts() && !det.jdk);
        assert!(det.cacerts_modified.is_some());
        #[cfg(unix)]
        assert_eq!(mine[0].shared, vec!["jdk8".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
