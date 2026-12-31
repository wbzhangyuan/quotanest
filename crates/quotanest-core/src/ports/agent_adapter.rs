//! AgentAdapter 端口：领域层怎么问一个 Agent 客户端它知道什么，
//! 又始终不知道自己在跟哪个 Agent 说话。
//!
//! adapter 只翻译，从不判断。回合状态、额度告警、读取节奏都是领域规则，
//! 对所有 Agent 只写一次。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::{Platform, PortResult, ReadOffset};
use crate::domain::{AgentInfo, Evidence, Installation, QuotaError, QuotaReading};

/// 一个描述，加上这个 Agent 恰好具备的若干能力。
/// 能力缺席是常态：API key 版 Claude 没有额度，Antigravity 没有本地日志，
/// Codex 第一版只做额度。
///
/// 两个能力工厂返回 `Arc`：Registry 一次取好就长期持有到下一次探测，
/// adapter 被要求不在 `detect()` 与能力之间保存 IO 状态（见 docs/05 Agent 适配层）。
#[async_trait]
pub trait AgentAdapter: Send + Sync {
    /// 这个 Agent 的 id 与显示名。
    fn info(&self) -> &AgentInfo;

    /// 该适配器是否具备套餐额度查询能力（与本机当前是否登录或装有 CLI 无关）。
    fn supports_quota(&self) -> bool {
        false
    }

    /// 在这台机器上找这个 Agent：可执行文件、数据目录、版本。
    /// `Ok(None)` 表示没装；`Err` 表示探测本身出错，两者在 Registry 里记不同的 notice。
    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>>;

    /// 这个 Agent 没有办法报告额度时返回 `None`。
    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>>;

    /// 这个 Agent 不留本地活动记录时返回 `None`。
    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>>;
}

/// 读还剩多少额度。慢操作：要拉子进程或走网络。
#[async_trait]
pub trait QuotaCapability: Send + Sync {
    /// 失败返回 [`QuotaError`]——它是领域层的分类错误，不是端口错误：
    /// 面向用户的文案由领域层据此生成，adapter 永远不产出文案。
    async fn read(&self) -> Result<QuotaReading, QuotaError>;
}

/// 调用方用来问「某个文件上次读到哪里」的回调。
///
/// 没读过返回 `None`，adapter 从 0 开始。**是个回调而不是一张表**：
/// 「首轮全量回读」这类改写偏移的策略才能只改调用方一处，adapter 一行都不动。
pub type OffsetLookup<'a> = &'a (dyn Fn(&str) -> Option<ReadOffset> + Send + Sync);

/// 完整文件的批次接收器。同步提交后返回是否继续；返回 false 后采集立即停止交付。
/// 不切开单个文件，避免同文件新版与回退用量的过滤边界发生变化。
pub type ActivitySink<'a> = &'a mut (dyn FnMut(ActivityBatch) -> bool + Send);

/// 读会话、回合与 token：按偏移增量读本地记录，翻译成证据。
#[async_trait]
pub trait ActivityCapability: Send + Sync {
    /// 这些目录发生变化就该调一次 [`ActivityCapability::collect`]。
    fn watched_directories(&self) -> &[String];

    /// 从调用方给的偏移起读一轮。
    ///
    /// `now` 是本轮的时间，`offset_of` 用来问某个文件上次读到哪里（没读过返回 `None`，
    /// 从 0 开始）。采集不按时间挑文件：`history` 是会话与报告的窗口，不是采集的输入。
    ///
    /// adapter 只读和翻译：它不写 Store，也不决定提交顺序。返回的
    /// [`ActivityBatch`] 由应用层按固定顺序落地，见 [`ActivityBatch`] 的说明。
    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch>;

    /// 按完整文件逐批交付，接收器提交后释放该批内存。默认保留旧 collect 实现的兼容性；
    /// 真实文件配方覆盖本方法，在同一次目录遍历中交付。已交付文件在后续失败时仍然有效。
    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        let batch = self.collect(now, offset_of).await?;
        emit(batch);
        Ok(())
    }
}

/// 一轮 [`ActivityCapability::collect`] 的产物：证据、新偏移、要撤回的来源。
///
/// 应用层拿到后按固定顺序提交，at-most-once 只在这一处保证：
/// 撤回（`Store::forget_source`）→ 喂状态机 → `Store::record_usage` →
/// `Store::save_offset`。偏移最后落，中间崩溃只会重读同一段字节，由账本的幂等写
/// 吸收：不会多算，也不会少算。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityBatch {
    /// 本轮翻译出的证据，按 adapter 观察到的顺序。
    ///
    /// [`Evidence`] 是值相等的，所以两个批次只要内容一样就相等，
    /// 测试里可以直接拿整批断言。
    pub evidence: Vec<Evidence>,

    /// 文件路径 → 读完本轮之后的新偏移。只含本轮实际读过的文件：
    /// 没读的文件不在这里，调用方也就不会动它们已存的偏移。
    /// [`ActivityBatch::reset_sources`] 里的文件本轮从 0 重读，这里给的是重读之后的偏移。
    pub offsets: BTreeMap<String, ReadOffset>,

    /// 检测到被重写的文件：变小、大小不变但修改时间变了、或内容比已存偏移还短。
    /// 调用方必须先对每个来源调 `Store::forget_source` 再喂
    /// [`ActivityBatch::evidence`]，否则重读出来的事件会和旧事件一起留在账本里。
    pub reset_sources: Vec<String>,
}
