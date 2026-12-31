use zyglance_plugin_sdk::package::Package;
fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        return Err("用法：zyglance-plugin-check <package.qn> <platform>".into());
    }
    zyglance_plugin_sdk::package::validate_package_name(&args[1])?;
    let metadata = std::fs::metadata(&args[1]).map_err(|e| e.to_string())?;
    if metadata.len() > zyglance_plugin_sdk::MAX_PACKAGE_BYTES as u64 {
        return Err("插件包超过 64 MiB".into());
    }
    let package = Package::read(
        &std::fs::read(&args[1]).map_err(|e| e.to_string())?,
        &args[2],
    )?;
    println!(
        "{} v{} SHA-256 {}",
        package.manifest.id, package.manifest.version, package.digest
    );
    Ok(())
}
