#[test]
fn menu_icon_stays_small_and_preserves_template_transparency() {
    // 防止大尺寸原图重新进入 UI 线程的托盘 PNG 编码路径。
    let icon =
        tauri::image::Image::from_bytes(include_bytes!(concat!(env!("OUT_DIR"), "/tray-menu.png")))
            .unwrap();
    assert_eq!((icon.width(), icon.height()), (54, 54));
    let alpha: Vec<_> = icon
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3])
        .collect();
    assert!(alpha.contains(&0), "模板图标必须保留透明背景");
    assert!(alpha.contains(&255), "Q 形轮廓不能丢失");
    assert!(alpha.iter().any(|a| *a > 0 && *a < 255), "缩放保留抗锯齿");
}
