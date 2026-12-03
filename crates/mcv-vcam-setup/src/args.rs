//! Analyse de la ligne de commande : verbes fixes uniquement, aucun argument
//! libre (ni chemin, ni CLSID, ni cle de registre).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use crate::error::SetupError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Install,
    Uninstall,
    Verify,
}

/// `args` ne contient pas le nom du programme. Exactement un verbe, en
/// minuscules, sans rien d'autre.
pub fn parse<I, S>(args: I) -> Result<Command, SetupError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut it = args.into_iter();
    let (Some(first), None) = (it.next(), it.next()) else {
        return Err(SetupError::Usage);
    };
    match first.as_ref() {
        "install" => Ok(Command::Install),
        "uninstall" => Ok(Command::Uninstall),
        "verify" => Ok(Command::Verify),
        _ => Err(SetupError::Usage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_verbs_are_accepted() {
        assert_eq!(parse(["install"]), Ok(Command::Install));
        assert_eq!(parse(["uninstall"]), Ok(Command::Uninstall));
        assert_eq!(parse(["verify"]), Ok(Command::Verify));
    }

    #[test]
    fn unknown_subcommand_or_extra_args_are_refused() {
        let none: [&str; 0] = [];
        assert_eq!(parse(none), Err(SetupError::Usage));
        for bad in [
            "",
            "Install",
            "INSTALL",
            " install",
            "install ",
            "register",
            "-h",
            "--help",
            "/?",
            "install\0",
            "allow-user",
            r"C:\x.dll",
        ] {
            assert_eq!(parse([bad]), Err(SetupError::Usage), "{bad:?}");
        }
        assert_eq!(parse(["install", "extra"]), Err(SetupError::Usage));
        assert_eq!(parse(["install", r"C:\evil.dll"]), Err(SetupError::Usage));
        assert_eq!(parse(["install", "uninstall"]), Err(SetupError::Usage));
        assert_eq!(
            parse(["verify", "{D70BF222-594A-4E9D-B960-86E17ACF209F}"]),
            Err(SetupError::Usage)
        );
    }
}
