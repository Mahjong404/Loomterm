use super::*;
use crate::{
    protocol::SURFACE_EXPIRED,
    remote_surface::RemoteSurface,
    surface::{ImageRef, SurfaceHeader},
};

#[test]
fn kitty_pixels_and_placements_belong_to_the_current_terminal() {
    let root = env::temp_dir().join(format!("lim-{}", &identity().unwrap().id[..12]));
    let state = root.join("state");
    let mut fixture = Fixture {
        root,
        endpoint: Endpoint::new(&state).unwrap(),
        client: RpcClient::new(state).unwrap(),
        children: Vec::new(),
    };
    fixture.start();
    until("Daemon readiness", || {
        fixture.client.request(Request::Status).ok()
    });
    #[cfg(windows)]
    let program = vec![
        env::var("LOOMTERM_TEST_POWERSHELL").unwrap_or_else(|_| "powershell.exe".into()),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        r#"$esc=[char]27; function Kitty($body) { [Console]::Write(('{0}_G{1}{0}\' -f $esc,$body)) }; Kitty 'a=T,i=42,p=1,s=1,v=1,c=2,r=2,C=1,q=2;/wAA/w=='; Kitty 'a=p,i=42,p=2,c=2,r=2,z=1,C=1,q=2'; [void][Console]::ReadLine(); Kitty 'a=T,i=42,p=1,s=1,v=1,c=2,r=2,C=1,q=2;AP8A/w=='; [void][Console]::ReadLine(); Kitty 'a=d,d=I,i=42,q=2'; [void][Console]::ReadLine()"#.into(),
    ];
    #[cfg(unix)]
    let program = vec![
        "/bin/sh".into(),
        "-c".into(),
        r#"kitty() { printf '\033_G%s\033\\' "$1"; }; kitty 'a=T,i=42,p=1,s=1,v=1,c=2,r=2,C=1,q=2;/wAA/w=='; kitty 'a=p,i=42,p=2,c=2,r=2,z=1,C=1,q=2'; read -r line; kitty 'a=T,i=42,p=1,s=1,v=1,c=2,r=2,C=1,q=2;AP8A/w=='; read -r line; kitty 'a=d,d=I,i=42,q=2'; read -r line"#.into(),
    ];
    let Reply::Terminal { status } = fixture
        .call(Request::Create(LaunchSpec {
            cwd: fixture.root.clone(),
            program,
            env: Vec::new(),
            size: GridSize::default(),
            shell_integration: Some(false),
            config: None,
            palette: None,
        }))
        .reply
    else {
        panic!("create Kitty probe");
    };
    let terminal = status.terminal;
    let mut viewport = RemoteSurface::default();
    let mut capture = || {
        viewport.refresh(&fixture.client, &terminal).unwrap();
        viewport.header().unwrap().clone()
    };
    let page = |header: &SurfaceHeader, image: ImageRef| {
        fixture
            .call(Request::ImagePage {
                terminal: terminal.clone(),
                revision: header.revision,
                version: image.version,
                offset: 0,
            })
            .reply
    };
    let step = || {
        let bytes = if cfg!(windows) { b"go\r" } else { b"go\n" }.to_vec();
        assert!(matches!(
            fixture
                .call(Request::Input {
                    terminal: terminal.clone(),
                    bytes,
                    gui: None,
                })
                .reply,
            Reply::Ok
        ));
    };
    let first = until("two Kitty placements", || {
        let header = capture();
        (header.images.len() == 2).then_some(header)
    });
    let image = first.images[0].image;
    assert_eq!(first.images[1].image, image);
    let Reply::ImagePage { page: red } = page(&first, image) else {
        panic!("fetch red pixels");
    };
    assert_eq!(red.decode(image, 0).unwrap(), [255, 0, 0, 255]);
    step();
    let second = until("replacement Kitty image", || {
        let header = capture();
        header
            .images
            .first()
            .filter(|placement| placement.image != image)?;
        Some(header)
    });
    let green = second.images[0].image;
    let Reply::ImagePage { page: pixels } = page(&second, green) else {
        panic!("fetch green pixels");
    };
    assert_eq!(pixels.decode(green, 0).unwrap(), [0, 255, 0, 255]);
    assert!(matches!(
        page(&first, image),
        Reply::Error {
            code: SURFACE_EXPIRED,
            ..
        }
    ));
    step();
    let empty = until("Kitty image deletion", || {
        let header = capture();
        header.images.is_empty().then_some(header)
    });
    assert!(empty.revision > second.revision);
    assert!(matches!(
        page(&second, green),
        Reply::Error {
            code: SURFACE_EXPIRED,
            ..
        }
    ));
}
