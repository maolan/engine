pub fn encode_osc_string(buf: &mut Vec<u8>, value: &str) {
    buf.extend_from_slice(value.as_bytes());
    buf.push(0);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

pub fn encode_osc_int(buf: &mut Vec<u8>, value: i32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

pub fn encode_osc_float(buf: &mut Vec<u8>, value: f32) {
    buf.extend_from_slice(&value.to_be_bytes());
}

pub fn build_osc_packet(address: &str, type_tags: &str, args: &[OscArg]) -> Vec<u8> {
    let mut buf = Vec::new();
    encode_osc_string(&mut buf, address);
    encode_osc_string(&mut buf, &format!(",{type_tags}"));
    for arg in args {
        match arg {
            OscArg::String(s) => encode_osc_string(&mut buf, s),
            OscArg::Int(i) => encode_osc_int(&mut buf, *i),
            OscArg::Float(f) => encode_osc_float(&mut buf, *f),
        }
    }
    buf
}

pub fn build_error_packet(reason: &str) -> Vec<u8> {
    build_osc_packet("/error", "s", &[OscArg::String(reason.to_string())])
}

#[derive(Debug, Clone)]
pub enum OscArg {
    String(String),
    Int(i32),
    Float(f32),
}
