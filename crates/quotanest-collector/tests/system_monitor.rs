use quotanest_collector::platform::system_monitor::SystemSampler;
use quotanest_core::domain::system_monitor::{SystemSelection, SystemSnapshot};

#[test]
fn disabled_sampling_never_exposes_previous_metrics() {
    let mut sampler = SystemSampler::default();
    let enabled = SystemSelection {
        ram: true,
        cpu: true,
        disk: true,
        ..Default::default()
    };
    // 首个 CPU 样本必须建立基线；不要求 CI 有可读取的 GPU 或网络。
    assert_eq!(sampler.sample(enabled).cpu, None);
    assert_eq!(
        sampler.sample(SystemSelection::default()),
        SystemSnapshot::default()
    );
    assert_eq!(sampler.sample(enabled).cpu, None);
}
