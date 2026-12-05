use spike_proto::*;
use std::io::{ErrorKind, Read};

fn rows() -> Vec<Row> {
    vec![Row {
        index: 0,
        cells: vec![Cell {
            ch: 'a',
            fg: Rgb(1, 2, 3),
            bg: Rgb::default(),
            flags: flags::BOLD,
        }],
    }]
}

fn server_msgs() -> Vec<ServerMsg> {
    let cursor = Cursor {
        row: 0,
        col: 1,
        visible: true,
    };
    vec![
        ServerMsg::Snapshot {
            cols: 1,
            rows: 1,
            lines: rows(),
            cursor,
        },
        ServerMsg::Update {
            seq: 7,
            cols: 1,
            rows: 1,
            changed: rows(),
            cursor,
            sent_at_us: 42,
        },
        ServerMsg::Exited,
    ]
}

fn client_msgs() -> Vec<ClientMsg> {
    vec![
        ClientMsg::Hello {
            proto: PROTO_VERSION,
        },
        ClientMsg::Input(b"ls\r".to_vec()),
        ClientMsg::Resize { cols: 80, rows: 24 },
        ClientMsg::Ack { seq: 7 },
    ]
}

fn encode_all() -> Vec<u8> {
    let mut buf = Vec::new();
    for m in server_msgs() {
        write_msg(&mut buf, &m).unwrap();
    }
    for m in client_msgs() {
        write_msg(&mut buf, &m).unwrap();
    }
    buf
}

fn decode_all<R: Read>(r: R) {
    let mut reader = FrameReader::new(r);
    for m in server_msgs() {
        assert_eq!(reader.read_msg::<ServerMsg>().unwrap(), Some(m));
    }
    for m in client_msgs() {
        assert_eq!(reader.read_msg::<ClientMsg>().unwrap(), Some(m));
    }
    assert_eq!(reader.read_msg::<ServerMsg>().unwrap(), None);
}

/// Returns at most `n` bytes per read call.
struct Trickle<'a> {
    data: &'a [u8],
    n: usize,
}
impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.n.min(buf.len()).min(self.data.len());
        buf[..k].copy_from_slice(&self.data[..k]);
        self.data = &self.data[k..];
        Ok(k)
    }
}

#[test]
fn proto_version_is_2() {
    assert_eq!(PROTO_VERSION, 2);
}

#[test]
fn roundtrip_each_message_kind() {
    decode_all(&encode_all()[..]);
}

#[test]
fn reads_frames_split_across_reads() {
    let buf = encode_all();
    decode_all(Trickle { data: &buf, n: 3 });
}

#[test]
fn two_frames_in_one_read_both_returned() {
    let mut buf = Vec::new();
    write_msg(&mut buf, &ClientMsg::Ack { seq: 1 }).unwrap();
    write_msg(&mut buf, &ClientMsg::Ack { seq: 2 }).unwrap();
    let mut reader = FrameReader::new(Trickle {
        data: &buf,
        n: usize::MAX,
    });
    assert_eq!(
        reader.read_msg::<ClientMsg>().unwrap(),
        Some(ClientMsg::Ack { seq: 1 })
    );
    assert_eq!(
        reader.read_msg::<ClientMsg>().unwrap(),
        Some(ClientMsg::Ack { seq: 2 })
    );
    assert_eq!(reader.read_msg::<ClientMsg>().unwrap(), None);
}

#[test]
fn eof_mid_frame_is_error() {
    let mut buf = Vec::new();
    write_msg(&mut buf, &ServerMsg::Exited).unwrap();
    write_msg(&mut buf, &ServerMsg::Exited).unwrap();
    buf.pop();
    let mut reader = FrameReader::new(&buf[..]);
    assert_eq!(
        reader.read_msg::<ServerMsg>().unwrap(),
        Some(ServerMsg::Exited)
    );
    let err = reader.read_msg::<ServerMsg>().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
}

#[test]
fn oversized_length_rejected() {
    let len: u32 = 65 * 1024 * 1024;
    let buf = len.to_le_bytes().to_vec();
    let mut reader = FrameReader::new(&buf[..]);
    let err = reader.read_msg::<ServerMsg>().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}
