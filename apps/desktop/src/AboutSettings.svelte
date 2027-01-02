<script lang="ts">
  import { version } from "../src-tauri/tauri.conf.json";
  import logo from "./assets/logo.png";
  import projects from "./lib/open-source-projects.json";
  import { openReferenceRepository } from "./ipc";

  let opening = $state<string | null>(null);
  let openError = $state("");
  async function openRepository(id: string) {
    if (opening !== null) return;
    opening = id;
    openError = "";
    try { await openReferenceRepository(id); }
    catch (cause) { openError = `打开 GitHub 仓库失败：${String(cause)}`; }
    finally { opening = null; }
  }

  // 按北京时间归日，合并 main 与当前版本已实现的用户可见变化；每条含标签且不超过 100 字。
  const updates = [
    { version, title: "待发布", items: [
      "【修复】多显示器与 macOS 内建屏打开托盘弹窗时按目标屏幕自动限高并重新定位，确保顶部标题栏与底部按钮始终完整可见。",
      "【删除】暂时移除托盘弹窗、设置页与系统通知中的预警通知功能。",
      "【优化】年度总结首次统计后只处理新增用量。补录、修正或移除来源后，统计也会随之更新。",
      "【修复】大账本可分批同步。跨设备重复的 Codex 记录只计一次，断线后保留上次完整结果。",
      "【修复】切换年度时停用旧卡片导出，多余平台合并为其他，支持下载最大 8 MiB 的高清图片。",
      "【修复】重连后恢复实时更新，筛选来源消失后自动显示全部。额度通知按触发账号独立判断，不受文字变色开关影响。",
      "【修复】Windows 11 可以通过安装包安装 QuotaNest，番茄钟与 Skill 使用率随应用启动，后台运行时不会弹出控制台窗口。",
      "【新增】接入 Gemini App（gemini.google.com）5 小时与每周额度显示：通过本机回环桥接端口（127.0.0.1:47835）接收配套浏览器扩展推送的纯数值快照，零 Cookie 离开浏览器。",
      "【新增】「预警与通知」升格为 QuotaNest 系统基础能力并接入本机系统通知，支持全局开关、默认冷却、权限检查与测试通知，插件可通过公共 API 1.5 调用。",
      "【优化】AI 额度预警规则挂载到「基础设置 → 预警与通知」并支持单规则测试预警；额度获取频率移至「AI 额度与用量 → 套餐余额」统一管理。",
      "【优化】设置按基础、功能、扩展与维护分组。安装、启停或卸载插件后，功能入口和搜索结果同步更新。",
      "【新增】在菜单栏设置中预览当前摘要，拖动项目或使用方向键调整显示顺序。上传与下载共用一个网速位置。",
      "【新增】集成 Pi、OpenCode、Gemini CLI、Copilot、Cursor、Kimi、DeepSeek、GLM、Cline、Roo、Goose、Kiro 等共 19 家主流 Agent，本机装有即自动检测并默认启用额度与 Token 统计。",
      "【新增】AI 额度与用量插件新增「AI 来源」管理页，可查看本机已检测来源与能力标签，随时按来源启停，并在弹窗和主界面独立开关显示。",
      "【新增】在设置里打开「环境检测」，查看本机采集服务、用量插件、命令、日志和额度读取状态及处理建议。",
      "【修复】支持从新版 ChatGPT 和 Codex 桌面应用读取额度。即使找不到 Codex 命令，也能从本机会话日志统计 Token。",
      "【优化】托盘弹窗的「Token 用量」改为外部大卡片加紧凑分割列表，专项模型额度默认折叠并提示已用尽状态。",
      "【新增】系统监控支持在菜单栏显示启动磁盘的已用百分比，可在插件设置中开关 DISK。",
      "【修复】关闭番茄钟显示后，主界面隐藏「番茄钟用时」入口。如果正在查看该页，会自动返回「总览」。",
      "【优化】总览的 Token 数量统一使用 K、M、B，保留一位小数。",
    ] },
    { date: "2026-12-02", version: "0.4.1", title: "日期范围联动与内置插件更新", items: [
      "【修复】总览和使用分析的自定义时间范围支持起止日期联动。选择的日期越过另一端时，另一端会自动跟随。",
      "【修复】应用更新后，符合条件的内置插件会自动更新，并保留原有启用状态、设置和历史。",
      "【新增】可在 AI 额度与用量设置中关闭套餐余额获取，本地 Token 用量统计继续运行。",
      "【新增】菜单栏显示内容新增 Antigravity 开关，可选 5 小时或整周额度。开启后，其用量计入菜单栏今日 Token。",
    ] },
    { date: "2026-11-26", version: "0.3.6", title: "设置工作台", items: [
      "【优化】设置页新增顶栏搜索和保存提示。可从侧栏直达插件，或在插件概览中查看已安装项目。",
      "【优化】设置分组在宽窗口并排显示，窄窗口自动改为上下排列，并跟随系统切换浅色与深色。",
    ] },
    { date: "2026-11-20", items: [
      "【优化】移除托盘弹窗顶栏右侧的冗余日期与时间显示，顶部工具栏更简洁。",
      "【修复】更换更平滑的六齿设置图标，并修正托盘弹窗打开账号登录框时遮罩未贴合外层圆角的问题。",
      "【优化】重设计托盘弹窗为统一插件卡片体系：顶部单行精简、额度卡片主次分层、日历改全宽周历、内存补齐压力条与 Top 5 占比条，适配浅深色模式。",
      "【新增】Antigravity 额度展示补齐 Claude / GPT（5 小时与每周）及 Gemini 4 Argon（每周）模型分组。",
      "【优化】弹窗显示中的 Claude 与 Claude Fable 合并为一行三联选项（关闭 / 常规额度 / 含 Fable），布局更清晰。",
      "【修复】补齐 Antigravity 会话输出速度估算，明细表不再只显示横线；托盘弹窗中的工具卡片改为每行单个纵向排列。",
      "【新增】接入本机官方 agy CLI 的 5 小时与每周额度读取，支持 Antigravity 弹窗显示开关、预警规则与双端活动目录。",
      "【新增】用量插件设置新增“主界面显示”页，可按工具（Codex / Claude / Antigravity）独立控制在主界面中的显示，隐藏后后台照常采集。",
    ] },
    { date: "2026-11-19", items: [
      "【新增】支持统计本机 Antigravity（agy）全部有效模型的 Token 用量，在弹窗、平台筛选与模型列表显示原厂图标，并纳入菜单栏今日 Token。",
    ] },
    { date: "2026-10-16", items: [
      "【新增】关于页增加开源项目致谢和 GitHub 仓库地址，名称由来合并到软件简介。",
      "【优化】内存排行去掉重复说明，表格列名统一为“内存占用 Top 5”。",
      "【新增】系统监控插件在弹窗显示内存使用率、已用交换内存和占用最高的 5 个程序，同一应用的多个进程合并统计。",
    ] },
    { date: "2026-10-15", items: [
      "【优化】插件管理改为左侧搜索列表、右侧设置详情，支持标签切换；插件信息和显示规则按需展开。",
      "【优化】插件统一使用 .qn 安装包，在插件管理中选择文件即可安装并自动启用，无需解压或处理代码。",
      "【修复】弹窗用量图按刻度文字宽度预留空间，避免较大数值的首位数字被裁切。",
      "【调整】窗口置顶、菜单栏和 Dock 图标、登录启动及启动窗口集中到通用设置，隐藏刘海插件仅保留刘海功能。",
      "【修复】关闭 Dock 常驻后，打开主界面或设置仍正常显示软件图标，最小化后也可从 Dock 恢复。",
    ] },
    { date: "2026-10-14", items: [
      "【新增】总览增加 Token 活动热点图，每格一天，颜色越深用量越大；与趋势图并排显示，窄窗口自动上下排列。",
      "【调整】番茄钟用时移到设备管理下方的独立菜单，总览更专注于 AI 额度与用量。",
    ] },
    { date: "2026-10-10", items: [
      "【优化】日历移除工作日与休息日标记的重复说明。",
      "【优化】插件管理移除安装包校验与依赖等技术信息，设置页面更简洁。",
    ]},
    { date: "2026-10-09", items: [
      "【修复】数据库临时锁定时保留原账本并提示错误；旧历史导入失败后可重试。",
      "【修复】修正部分 Codex 使用记录的速度计算，以及退出后旧采集结果继续写入的问题。",
      "【优化】番茄钟历史分页读取，大量记录不再中断后台；停用用量插件后仍可查看番茄钟报表。",
      "【优化】插件设置支持折叠，搜索自动展开；偏好读取失败可重试，日历保存失败恢复原选择。",
      "【调整】日历、额度与用量、系统监控和刘海设置集中到插件管理中的对应插件，搜索可直接定位设置项。",
      "【调整】日历、AI 额度与用量、系统监控、隐藏刘海改为独立插件，可分别停用或卸载；原设置和历史保留。",
      "【调整】日历显示开关移到插件管理中的日历设置；隐藏卡片后设置仍保留。",
      "【新增】已安装插件增加“打开所在位置”，可直接在 Finder 中查看插件文件。",
      "【新增】设置增加插件管理，可安装本地插件包、启用、停用和卸载；开发者可加载构建后的插件目录。",
      "【优化】番茄钟作为独立插件运行，关闭弹窗仍继续计时；停用保存用时，卸载保留历史与设置。",
      "【调整】番茄钟显示开关移到插件管理中的番茄钟设置，统一控制卡片与报表；隐藏后继续计时，停用才停止后台。",
    ]},
    { date: "2026-10-08", items: [
      "【新增】上传、下载速度可分别设置 3–8 个数值字符（含小数点），菜单栏右侧随长度自动调整宽度。",
      "【优化】番茄钟专注与休息切换时，选中背景左右平滑滑动；减少动态效果时直接切换。",
      "【新增】用量汇总增加缓存命中率和估算总成本；详细用量明细与导出增加成本、估算速度，移除操作列。",
      "【新增】日历支持自定义每周作息，可自由勾选休息日，其余星期标为上班，周末也可以设为上班日。",
      "【新增】日历可显示法定调休，官方放假与补班优先于个人作息；已核对 2024–2026 年安排，未覆盖年份会提示。",
      "【优化】移除登录和注册窗口底部的“账号服务暂未开放”文字。",
      "【新增】日历可设置星期起始日与柔和列高亮，并显示农历、常见节日和工作日；支持单休、双休及指定大周交替。",
      "【优化】弹窗改为卡片布局，番茄钟使用圆环显示，日历与日程并排查看，设置和快捷操作更集中。",
      "【优化】日历默认显示所选日期所在的一周，点击月份可展开完整月历；详细 Token 图表可按需展开。",
    ]},
    { date: "2026-10-07", items: [
      "【新增】启用番茄钟后，主界面可查看今天、近 7 天和近 30 天的专注与休息用时图表，历史记录保存在本机。",
      "【新增】设置增加“隐藏刘海”，可让菜单栏移到刘海下方，并设置始终隐藏、双击隐藏和应用启动行为。",
      "【新增】弹窗中的 Token 用量、日历和番茄钟可单独展开或收起，日历和番茄钟也可在设置中关闭。",
      "【新增】日历支持切换月份、返回今天，允许系统权限后可查看 Mac 日程；番茄钟支持专注、休息、暂停和重置。",
    ]},
    { date: "2026-10-02", items: [
      "【优化】主界面背景配色与设置统一，内容区、侧栏和卡片改为纯色，浅色与深色外观同步调整。",
      "【修复】修改预警数值后立即切换开关也能保存，保存失败时保留后续操作并提示。",
      "【优化】趋势图支持方向键查看时段，较大的 Token 数字自动缩小字号，保持完整单行显示。",
      "【修复】改善部分目录读取失败、重复用量和夏令时切换日的统计问题。",
      "【修复】防止旧报告覆盖新数据，查询失败时不再显示旧图表；无效设置只跳过问题规则并保留原文件备份。",
      "【修复】小组件的 Token 缩写与任务栏保持一致，过期读数统一提示。",
      "【优化】减少历史采集和图表刷新的开销，避免慢连接积压数据；Windows 任务栏查询改为后台执行。",
      "【优化】托盘弹窗浅色背景改为不透明纯白，移除渐变和底层内容透出的效果，深色背景同步调整。",
      "【优化】设置窗口采用白色内容区与浅灰侧栏、控件，去掉渐变；深色外观同步调整。",
      "【修复】启动时等待额度数据不再误报失败，数据恢复后自动清除旧提示。",
    ]},
    { date: "2026-10-01", items: [
      "【新增】设置右上角支持搜索全部设置名称，点击结果可跳转定位，支持快捷键。",
      "【优化】预警规则改为独立卡片，模型和设备筛选单独显示，窄窗口自动换行。",
      "【删除】预警推送页移除顶部三张统计卡片，直接显示预警规则。",
      "【新增】任务栏支持拖动滑块调整项目间距，自动保存。",
      "【优化】网速显示保持固定宽度，数字和小数点最多三字符，自动换算单位并四舍五入。",
      "【优化】设置中的常驻显示入口统一命名为“任务栏”。",
      "【新增】设置侧栏支持收缩为菜单图标，也可拖动边缘调整宽度，并记住上次布局。",
      "【新增】任务栏设置增加 CPU、GPU、RAM、上传和下载速度开关，每 2 秒更新。",
      "【新增】加入 Windows 任务栏常驻显示，按可用空间布局；Windows 实机验收待完成。",
      "【修复】改善 Codex 额度读取，解决从桌面启动后找不到 Node 导致读数不更新的问题。",
    ] },
    { date: "2026-09-29", items: [
      "【新增】可设置每隔多少秒更新额度，默认 60 秒，不同账号可分别设置。",
      "【优化】弹窗显示移到设置中的独立菜单，查找和调整更方便。",
      "【优化】弹窗显示中的“今日 Token”改名为“Token 用量”，同时控制用量数字和图表。",
      "【修复】只有周额度的账号不再能误选 5 小时，并显示原因；额度未获取时显示等待提示。",
      "【优化】额度周期说明收进右侧橘黄色提示图标，点击即可查看，页面更简洁。",
    ] },
    { date: "2026-09-26", items: [
      "【新增】弹窗内容可单独开关，支持 Codex、Claude、Claude Fable 和 Token 用量。",
      "【优化】选择统计日期时使用统一的日历样式，适配浅色和深色外观。",
      "【优化】缩小设备管理中数据总览卡片的多余空白。",
      "【修复】切换日历月份时，日期选择框不再意外关闭。",
      "【删除】预警推送表格移除任务栏和弹窗显示开关，两类显示内容分别在对应设置中调整。",
    ] },
    { date: "2026-09-24", items: [
      "【新增】设置增加“通用”和“关于”，可查看软件版本、简介和更新日志。",
      "【新增】预警表格可直接修改提醒额度和推送间隔；消息发送功能尚未开放。",
      "【优化】电脑顶部菜单改用中文，可直接打开各项设置。",
      "【优化】重新整理总览和设备管理页面，放大用量趋势图，统一按钮和下拉选项的样式。",
      "【优化】设备管理可搜索、筛选用量明细，并将结果导出为表格文件。",
      "【优化】趋势图按筛选结果汇总，减少无用量时段的空白，并完整标出一天的结束时间。",
      "【优化】用量占比按来源汇总，鼠标移到图上可查看用量，中央数字自动适应空间。",
      "【优化】补读本机保存的较早使用记录，让历史用量统计更完整。",
      "【修复】改善重复记录的识别，减少用量重复统计和重启后漏记的问题。",
      "【修复】更新后读取旧记录失败时，不再误判为文件损坏，原有记录会保留。",
      "【修复】缓存写入用量为零时仍保留统计卡片，小组件设置的关闭按钮也恢复正常样式。",
      "【删除】移除主界面的重复入口和未启用的铃铛按钮，账号设置与表格导出保留在对应页面。",
      "【删除】移除预警表格的账号列、账号筛选和单独编辑区，常用选项直接在表格内修改。",
    ] },
    { date: "2026-09-23", items: [
      "【新增】可为不同来源和账号设置低额度提醒，调整提醒百分比和文字变色开关。",
      "【优化】鼠标移到用量图表上立即显示数值，无需等待。",
      "【优化】历史用量只在记录变化时重新计算，减少不必要的刷新。",
      "【优化】使用工具各自的图标，隐藏尚未使用的来源，让页面更清楚。",
      "【修复】只有一种用量来源时，占比圆环也能完整显示。",
      "【修复】读取历史用量失败时显示错误提示，避免把读取失败显示成没有用量。",
      "【修复】调整提醒额度后减少重复提醒；导出的部分文字不再被表格软件误当作公式。",
      "【优化】账号页面未登录时禁用切换入口，资料没有改动时禁用保存和取消按钮。",
      "【新增】注册页面增加邮箱验证码输入入口，账号服务尚未开放。",
      "【删除】总览移除重复的详细记录，主界面不再按账号拆分历史用量。",
    ] },
    { date: "2026-09-22", items: [
      "【新增】可选择软件时区，时间显示和每日用量统计会一起调整。",
      "【新增】可查询历史用量、比较两个时间段，并导出用量表格。",
      "【新增】桌面小组件提供多种尺寸，可选择显示额度、今日用量或用量明细。",
      "【新增】Codex 和 Claude 可分别选择任务栏显示周期，Claude Fable 的周额度可单独显示。",
      "【新增】提供登录、注册和账号管理页面，可预览头像与名称修改；账号服务尚未开放。",
      "【新增】可保存消息推送开关和提醒间隔，消息发送功能尚未开放。",
      "【优化】启动后自动持续更新，关闭窗口后仍可在后台记录用量。",
      "【优化】用不同颜色区分用量组成，额度不足时任务栏文字会变色。",
      "【优化】额度恢复时间显示具体日期，小组件底部统一显示更新时间。",
      "【修复】改善桌面小组件无法正常启动的问题，打开主窗口时可在 Dock 中找到应用。",
      "【修复】重启后恢复当前账号的额度，避免额度消失或混入其他账号的数据。",
      "【修复】设置文件损坏时仍可启动，并显示提示；统一各页面的额度百分比和过期提示。",
      "【删除】移除暂停和继续记录的操作入口，避免忘记恢复后遗漏用量。",
    ] },
    { date: "2026-09-21", items: [
      "【新增】提供桌面主界面和任务栏弹窗，集中查看 Codex、Claude Code 的额度与用量。",
      "【新增】支持 macOS 桌面小组件和任务栏额度显示，不打开主界面也能查看剩余额度。",
      "【新增】可单独选择任务栏显示内容，隐藏暂时不需要的信息。",
      "【新增】弹窗增加日、周、月、年用量图表，并记住上次选择的统计范围。",
      "【优化】统一软件图标、主题颜色和按钮布局，加快任务栏显示切换。",
    ] },
  ];
</script>

<div class="about-content">
  <section class="settings-section" aria-label="当前版本">
    <div class="settings-meta"><h2>当前版本</h2></div>
    <div class="settings-controls settings-table"><div class="settings-row identity">
      <div class="identity-name"><span class="logo" style={`mask-image:url('${logo}')`} aria-hidden="true"></span><strong>QuotaNest</strong></div>
      <span class="settings-badge">v{version}</span>
    </div></div>
  </section>
  <section class="settings-section" aria-labelledby="about-introduction">
    <div class="settings-meta"><h2 id="about-introduction">软件简介</h2></div>
    <div class="settings-controls">
      <p>QuotaNest 是一款 AI 编码工具的额度与用量管理应用，集中展示 Claude Code、Codex 与 Antigravity 的剩余额度、Token 消耗与历史趋势。支持任务栏摘要、桌面小组件及按模型和设备查看用量。</p>
      <p>Quota 表示“额度”，Nest 表示“巢”。QuotaNest 将分散的 AI 工具额度与用量信息汇集一处。</p>
    </div>
  </section>
  <section class="settings-section" aria-labelledby="about-open-source">
    <div class="settings-meta"><h2 id="about-open-source">开源致谢</h2><p>感谢以下开源项目的作者与贡献者提供实现参考。</p></div>
    <div class="settings-controls">
    <ul class="references settings-table">
      {#each projects as project (project.id)}
        <li class="settings-row"><div><strong>{project.name}</strong><p>{project.description}</p></div><a href={project.url} target="_blank" rel="noopener noreferrer" aria-disabled={opening !== null} aria-busy={opening === project.id} onclick={event => { event.preventDefault(); void openRepository(project.id); }}>{opening === project.id ? "正在打开…" : project.url}</a></li>
      {/each}
    </ul>
    {#if openError}<p class="error" role="alert">{openError}</p>{/if}
    </div>
  </section>
  <section class="settings-section" aria-labelledby="about-updates">
    <div class="settings-meta"><h2 id="about-updates">更新日志</h2></div>
    <div class="settings-controls">
      <ol class="updates">
        {#each updates as update (update.date ?? update.title)}
          <li>
            {#if update.version}<strong>v{update.version} · </strong>{/if}{#if update.date}<time datetime={update.date}>{update.date}</time>{/if}{#if update.title}<strong>{update.date ? " · " : ""}{update.title}</strong>{/if}
            <ul>{#each update.items as item}<li>{item}</li>{/each}</ul>
          </li>
        {/each}
      </ol>
    </div>
  </section>
</div>

<style>
  .identity { background: var(--bg); border-radius: 8px; }
  .identity-name { display: flex; align-items: center; gap: 8px; }
  .logo { flex: none; width: 24px; height: 24px; background: var(--accent); mask-size: contain; mask-position: center; mask-repeat: no-repeat; }
  p, li { color: var(--fg-muted); font-size: 13px; line-height: 1.6; }
  p { margin: 0; }
  p + p { margin-top: 8px; }
  .references { list-style: none; margin: 0; padding: 0; }
  .references li { flex-wrap: wrap; }
  .references strong { color: var(--fg); font-weight: 600; }
  .references p { font-size: 12px; }
  .references a { color: var(--accent); font-size: 12px; overflow-wrap: anywhere; text-underline-offset: 3px; }
  .references a[aria-disabled="true"] { cursor: wait; opacity: 0.6; }
  .error { color: var(--danger); overflow-wrap: anywhere; }
  .updates { list-style: none; margin: 0; padding: 0; }
  .updates > li + li { margin-top: 16px; }
  .updates :is(time, strong) { color: var(--fg); font-size: 13px; font-weight: 600; }
  .updates ul { margin: 5px 0 0; padding-left: 18px; }
  ul li + li { margin-top: 3px; }
</style>
