use super::*;

pub(super) fn no_args(args: OscArgs<'_>, action: Action) -> Result<Action, String> {
    if !args.is_empty() {
        return Err("Expected no arguments".to_string());
    }
    Ok(action)
}

pub(super) fn parse_connect(mut args: OscArgs<'_>, connect: bool) -> Result<Action, String> {
    let from_track = args.next_string()?;
    let from_port = args.next_int()? as usize;
    let to_track = args.next_string()?;
    let to_port = args.next_int()? as usize;
    let kind = parse_kind(&args.next_string()?)?;
    if connect {
        Ok(Action::Connect {
            from_track,
            from_port,
            to_track,
            to_port,
            kind,
        })
    } else {
        Ok(Action::Disconnect {
            from_track,
            from_port,
            to_track,
            to_port,
            kind,
        })
    }
}

pub(super) fn parse_kind(value: &str) -> Result<Kind, String> {
    match value {
        "audio" => Ok(Kind::Audio),
        "midi" => Ok(Kind::MIDI),
        _ => Err(format!("Expected 'audio' or 'midi', got '{value}'")),
    }
}
