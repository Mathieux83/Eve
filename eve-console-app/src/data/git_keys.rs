use super::*;

/// Premier token exécutable de chaque segment d'une commande PowerShell.
/// Segments séparés par `;`, `|`, `&`, retours ligne et accolades, hors
/// chaînes quotées. Un token quoté en tête de segment est l'exécutable
/// (`& 'C:\...\gh.exe' pr list`) ; un mot dans une chaîne en argument
/// (`Write-Output 'git status'`) n'est jamais en tête, donc pas de faux
/// positif évident. Borné : pas un parseur PowerShell complet (here-strings
/// et substitutions complexes peuvent échapper, le tag explicite reste la
/// voie sûre).
/// Segments bruts d'une commande PowerShell : séparés par `;`, `|`, `&`,
/// retours ligne et accolades, hors chaînes quotées.
pub(super) fn segments(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut segment = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                segment.push(c);
                if c == q {
                    if q == '\'' && chars.peek() == Some(&'\'') {
                        segment.push(chars.next().unwrap());
                    } else {
                        quote = None;
                    }
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    segment.push(c);
                }
                ';' | '|' | '\n' | '{' | '}' => out.push(std::mem::take(&mut segment)),
                '&' => {
                    if chars.peek() == Some(&'&') {
                        chars.next();
                        out.push(std::mem::take(&mut segment));
                    } else if segment.trim().is_empty() {
                        segment.push(c); // opérateur d'appel en tête
                    } else {
                        out.push(std::mem::take(&mut segment));
                    }
                }
                _ => segment.push(c),
            },
        }
    }
    out.push(segment);
    out
}

/// Texte d'invocation d'un segment : trim, opérateur d'appel `&` retiré,
/// affectation en tête (`$x = git ...`) regardée après le `=`.
pub(super) fn segment_text(segment: &str) -> String {
    let text = segment.trim().trim_start_matches(['&', '(', ')']).trim();
    let mut text = text;
    while let Some((lhs, rhs)) = text.split_once('=') {
        let lhs = lhs.trim();
        if lhs.starts_with('$') && !lhs.contains(char::is_whitespace) {
            text = rhs.trim();
        } else {
            break;
        }
    }
    text.to_string()
}

/// Tokens d'un texte d'invocation, quotes simples/doubles retirées
/// (`''` échappé en chaîne simple). Borné : pas un parseur PowerShell.
pub(super) fn shell_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    if q == '\'' && chars.peek() == Some(&'\'') {
                        chars.next();
                        cur.push('\'');
                    } else {
                        quote = None;
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Textes d'invocation d'un segment, sous-invocation dépliée :
/// `cmd /c git ...` et `powershell -Command "git ..."` donnent aussi le
/// texte intérieur (revue 15a : détection et cible sur le vrai repo).
pub(super) fn invocation_texts(segment: &str) -> Vec<String> {
    let text = segment_text(segment);
    let mut out = vec![text.clone()];
    let tokens = shell_tokens(&text);
    if let Some(head) = tokens.first() {
        if matches!(exe_name(head).as_str(), "cmd" | "powershell" | "pwsh") {
            if let Some(pos) = tokens
                .iter()
                .position(|t| matches!(t.to_lowercase().as_str(), "/c" | "-command" | "-c"))
            {
                let inner = tokens[pos + 1..].join(" ");
                for inner_segment in segments(&inner) {
                    out.extend(invocation_texts(&inner_segment));
                }
            }
        }
    }
    out
}

pub(super) fn segment_heads(cmd: &str) -> Vec<String> {
    let mut heads = Vec::new();
    for segment in segments(cmd) {
        for text in invocation_texts(&segment) {
            if let Some(head) = shell_tokens(&text).into_iter().next() {
                heads.push(head);
            }
        }
    }
    heads
}

/// Nom d'exécutable normalisé d'une tête de segment (`...\gh.exe` -> `gh`).
pub(super) fn exe_name(head: &str) -> String {
    let base = head.rsplit(['\\', '/']).next().unwrap_or(head);
    let lower = base.trim_matches(['"', '\'']).to_lowercase();
    lower
        .strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(lower)
}

pub(super) fn invokes(line: &CommandLine, exe: &str) -> bool {
    segment_heads(&line.cmd)
        .iter()
        .any(|head| exe_name(head) == exe)
}

/// La commande invoque-t-elle `git` en tête d'un segment ? (amendement 3)
pub fn is_git(line: &CommandLine) -> bool {
    invokes(line, "git")
}

/// La commande invoque-t-elle `gh` en tête d'un segment ? (amendement 4)
pub fn is_gh(line: &CommandLine) -> bool {
    invokes(line, "gh")
}

/// Résout une cible de chemin (absolue, ou relative au `cwd`).
/// Variable (`$x`, `%VAR%`) ou relatif sans `cwd` : inconnue (`None`,
/// mutex global prudent côté appelant).
pub(super) fn resolve_target(raw: &str, cwd: Option<&str>) -> Option<String> {
    let raw = raw.trim().trim_matches(['"', '\'']);
    if raw.is_empty()
        || raw.contains('$')
        || raw.contains('%')
        || raw == "~"
        || raw.starts_with("~\\")
        || raw.starts_with("~/")
    {
        return None;
    }
    let bytes = raw.as_bytes();
    let absolute = raw.starts_with("\\\\")
        || raw.starts_with('/')
        || (bytes.len() >= 3 && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'));
    if absolute {
        Some(raw.to_string())
    } else {
        cwd.map(|c| format!("{c}\\{raw}"))
    }
}

/// Cibles explicites d'une invocation git (options globales
/// seulement, avant la sous-commande : `git log -C` n'est pas une
/// cible). `None` externe = pas d'option, `None` interne = cible
/// inexploitable. Sémantique git (ronde 3) : chaque `-C` répété est
/// relatif au précédent (chaîne résolue depuis le `cwd`), et un
/// `--git-dir`/`--work-tree` relatif s'interprète après cette chaîne,
/// même placé avant elle. `--work-tree` et `--git-dir` combinés
/// donnent deux cibles (les deux sont sérialisées) ; un seul des
/// deux laisse git découvrir l'autre moitié depuis le répertoire
/// effectif (chaîne `-C`/`cd` suivi), ajouté comme cible ; la
/// dernière occurrence de chaque drapeau gagne.
pub(super) fn git_explicit_targets(
    tokens: &[String],
    cwd: Option<&str>,
) -> Option<Vec<Option<String>>> {
    let mut effective: Option<String> = cwd.map(str::to_string);
    let mut seen_c = false;
    let mut git_dir: Option<Option<String>> = None;
    let mut work_tree: Option<Option<String>> = None;
    let mut i = 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if !tok.starts_with('-') || tok == "--" {
            break;
        }
        let lower = tok.to_lowercase();
        if tok == "-C" {
            seen_c = true;
            effective = tokens
                .get(i + 1)
                .and_then(|v| resolve_target(v, effective.as_deref()));
            i += 1;
        } else if let Some(rest) = tok.strip_prefix("-C").filter(|r| !r.is_empty()) {
            seen_c = true;
            effective = resolve_target(rest, effective.as_deref());
        } else if lower == "--git-dir" || lower == "--work-tree" {
            let slot = if lower == "--git-dir" {
                &mut git_dir
            } else {
                &mut work_tree
            };
            *slot = Some(tokens.get(i + 1).cloned());
            i += 1;
        } else if let Some((flag, _)) = ["--git-dir=", "--work-tree="]
            .iter()
            .find_map(|f| lower.strip_prefix(f).map(|rest| (*f, rest)))
        {
            let raw = tok[flag.len()..].to_string();
            if flag == "--git-dir=" {
                git_dir = Some(Some(raw));
            } else {
                work_tree = Some(Some(raw));
            }
        } else if matches!(lower.as_str(), "-c" | "--namespace" | "--super-prefix") {
            // Options globales à valeur séparée : sauter la valeur.
            i += 1;
        }
        i += 1;
    }
    if !seen_c && git_dir.is_none() && work_tree.is_none() {
        return None;
    }
    let both_flags = git_dir.is_some() && work_tree.is_some();
    let mut targets: Vec<Option<String>> = Vec::new();
    if let Some(raw) = work_tree {
        targets.push(raw.and_then(|v| resolve_target(&v, effective.as_deref())));
    }
    if let Some(raw) = git_dir {
        targets.push(
            raw.and_then(|v| resolve_target(&v, effective.as_deref()))
                .map(|p| strip_dot_git(&p)),
        );
    }
    if !both_flags {
        targets.push(effective);
    }
    Some(targets)
}

pub(super) fn strip_dot_git(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rsplit_once(['\\', '/']) {
        Some((parent, last)) if last.eq_ignore_ascii_case(".git") => parent.to_string(),
        _ => trimmed.to_string(),
    }
}

/// Retire un suffixe `.git` insensible à la casse (`Eve.GIT` -> `Eve`) :
/// le tag `git:Eve.GIT` et le repo `Eve` partagent la clé `repo:eve`.
pub(super) fn strip_dot_git_suffix(base: &str) -> &str {
    // Comparaison d'octets ASCII (ronde 3) : slicer `base[len-4..]`
    // paniquait sur un basename multi-octet (`€abc`, 6 octets). Si les
    // 4 derniers octets sont `.git`, `len-4` est une frontière de
    // caractère (le `.` est ASCII) et le slice final est sûr.
    let bytes = base.as_bytes();
    if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git") {
        &base[..base.len() - 4]
    } else {
        base
    }
}

/// `-StackName` présent (forme séparée, `:` ou `=`) : pile nommée
/// inconnue de nous, le répertoire résultant est inconnu (global
/// prudent, ronde 3).
pub(super) fn has_stack_name(tokens: &[String]) -> bool {
    tokens.iter().any(|t| {
        let lower = t.to_lowercase();
        lower == "-stackname"
            || lower.starts_with("-stackname:")
            || lower.starts_with("-stackname=")
    })
}

/// Argument d'un `cd`/`Set-Location`/`Push-Location` (flags
/// `-LiteralPath`/`-Path` sautés), résolu contre le répertoire
/// courant suivi. `cd -` (retour PS), l'absence d'argument
/// (domicile) et `-StackName` sont inconnus : mutex global prudent.
pub(super) fn cd_target(tokens: &[String], cwd: Option<&str>) -> Option<String> {
    if has_stack_name(tokens) {
        return None;
    }
    let mut i = 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.starts_with('-') {
            i += 1;
            continue;
        }
        return resolve_target(tok, cwd).map(|p| normalize_lexical(&p));
    }
    None
}

/// Cibles repo de chaque invocation git de la commande, dans l'ordre.
/// Le répertoire courant est suivi segment par segment (revue ronde 2) :
/// `cd`/`Set-Location` successifs et `git -C` relatif se résolvent
/// contre le courant suivi, jamais contre le `cwd` initial seul ;
/// `Push-Location`/`pushd` empilent le courant, `Pop-Location`/`popd`
/// le restaurent (pop sans push = courant inconnu, mutex global
/// prudent). Option explicite git prioritaire, sinon courant suivi.
/// `None` externe = aucune invocation git ; `None` interne = inconnue.
pub(super) fn git_target_paths(line: &CommandLine) -> Option<Vec<Option<String>>> {
    let mut targets: Vec<Option<String>> = Vec::new();
    let mut current: Option<String> = line.cwd.clone();
    let mut stack: Vec<Option<String>> = Vec::new();
    for segment in segments(&line.cmd) {
        for text in invocation_texts(&segment) {
            let tokens = shell_tokens(&text);
            let Some(head) = tokens.first() else { continue };
            match exe_name(head).as_str() {
                "cd" | "set-location" | "sl" => {
                    current = cd_target(&tokens, current.as_deref());
                }
                "pushd" | "push-location" => {
                    stack.push(current.clone());
                    current = cd_target(&tokens, current.as_deref());
                }
                "popd" | "pop-location" => {
                    current = if has_stack_name(&tokens) {
                        None
                    } else {
                        stack.pop().unwrap_or(None)
                    };
                }
                "git" => match git_explicit_targets(&tokens, current.as_deref()) {
                    Some(explicit) => targets.extend(explicit),
                    None => targets.push(current.clone()),
                },
                _ => {}
            }
        }
    }
    if targets.is_empty() {
        None
    } else {
        Some(targets)
    }
}

/// Normalisation lexicale d'un chemin Windows : `/` -> `\\`, `.` retiré,
/// `..` résolu sans toucher le disque (chemin inexistant).
pub(super) fn normalize_lexical(path: &str) -> String {
    let unified = path.replace('/', "\\");
    let unc = unified.starts_with("\\\\");
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("\\");
    if unc {
        format!("\\\\{joined}")
    } else {
        joined
    }
}

/// Racine repo d'un chemin : canonicalize si le chemin existe (résout
/// jonction/symlink/`..`), remontée bornée jusqu'à l'ancêtre portant
/// `.git` (fichier de worktree ou dossier) ; sinon chemin normalisé.
/// Retourne (racine normalisée minuscules, basename minuscules).
pub(super) fn repo_root(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let lexical = normalize_lexical(raw);
    if lexical.is_empty() {
        return None;
    }
    let canon = |p: &std::path::Path| -> Option<String> {
        std::fs::canonicalize(p).ok().map(|c| {
            c.to_string_lossy()
                .trim_start_matches(r"\\?\")
                .trim_end_matches('\\')
                .to_string()
        })
    };
    let start = canon(std::path::Path::new(&lexical)).unwrap_or(lexical);
    let mut root = start.clone();
    for ancestor in std::path::Path::new(&start).ancestors().take(32) {
        if ancestor.join(".git").exists() {
            root = canon(ancestor).unwrap_or_else(|| ancestor.to_string_lossy().to_string());
            break;
        }
    }
    let root = root.trim_end_matches('\\').to_lowercase();
    if root.is_empty() {
        return None;
    }
    let basename = strip_dot_git_suffix(root.rsplit('\\').next().unwrap_or(&root)).to_string();
    Some((root, basename))
}

/// Clé repo déduite du `cwd` : racine repo normalisée (voir `repo_root`).
/// Deux sous-dossiers du même worktree partagent la clé, deux worktrees
/// distincts gardent des clés distinctes (index.lock par worktree).
pub fn repo_key_from_cwd(cwd: Option<&str>) -> Option<String> {
    repo_root(cwd?).map(|(root, _)| root)
}

/// Ensemble de clés de mutex git d'une commande (revue 15a) : tag
/// normalisé (`repo:<basename minuscules>`, plus `path:<racine>` si le
/// tag est un chemin), racine déduite de chaque cible git (`-C`, `cd`,
/// sinon `cwd`) et racine du `cwd` — un git tagué `git:Eve` et un git
/// non tagué `cwd=...\\Eve` (ou sous-dossier) partagent `repo:eve` et se
/// sérialisent. Même basename sur deux repos distincts = sérialisation
/// prudente acceptée. Cible inconnue = clé `global` (sérialise contre
/// tout git). Vide = pas de mutex git.
pub fn git_mutex_keys(line: &CommandLine) -> Vec<String> {
    let tag = git_repo_tag(line);
    let targets = git_target_paths(line);
    if tag.is_none() && targets.is_none() {
        return Vec::new();
    }
    let mut keys: Vec<String> = Vec::new();
    let mut push = |key: String| {
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    if let Some(repo) = tag {
        let repo = repo.trim().trim_end_matches(['\\', '/']);
        let base = repo.rsplit(['\\', '/']).next().unwrap_or(repo);
        let base = strip_dot_git_suffix(base).to_lowercase();
        if !base.is_empty() {
            push(format!("repo:{base}"));
        }
        if repo.contains(['\\', '/']) {
            if let Some((root, _)) = repo_root(repo) {
                push(format!("path:{root}"));
            }
        }
    }
    let mut paths: Vec<Option<String>> = targets.unwrap_or_default();
    if line.cwd.is_some() {
        paths.push(line.cwd.clone());
    }
    for path in paths {
        match path.as_deref().and_then(repo_root) {
            Some((root, basename)) => {
                push(format!("repo:{basename}"));
                push(format!("path:{root}"));
            }
            // Cible inconnue : global seulement sans tag (le tag identifie
            // déjà le repo, pas de sérialisation contre tout git).
            None if tag.is_none() => push("global".to_string()),
            None => {}
        }
    }
    keys
}

/// Deux ensembles de clés git sont-ils en conflit ? Intersection, ou
/// `global` d'un côté face à un git de l'autre.
pub fn git_keys_conflict(a: &[String], b: &[String]) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && (a.iter().any(|k| k == "global" || b.contains(k)) || b.iter().any(|k| k == "global"))
}
