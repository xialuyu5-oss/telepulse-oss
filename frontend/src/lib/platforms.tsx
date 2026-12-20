import type { PlatformId, SourceKind } from '@/types'
import { cn } from '@/lib/utils'

/**
 * Platform registry: covers Telegram + mainstream China domestic & overseas video platforms + generic web.
 */
export interface PlatformDef {
  id: PlatformId
  name: string
  status: 'live' | 'soon'
  region: 'global' | 'domestic' | 'overseas'
  brand: string
  example: string
  blurb: string
}

export const PLATFORMS: PlatformDef[] = [
  {
    id: 'telegram',
    name: 'Telegram',
    status: 'live',
    region: 'global',
    brand: '#2AABEE',
    example: 't.me/频道名/消息ID',
    blurb: '公开频道、私密群组与收藏夹中的视频（MTProto 8–16 线程）',
  },
  // ——— 国内主流平台（默认直连） ———
  {
    id: 'bilibili',
    name: '哔哩哔哩',
    status: 'live',
    region: 'domestic',
    brand: '#FB7299',
    example: 'bilibili.com/video/BV…',
    blurb: 'BV/AV 视频、番剧、分 P 与合集，最高 1080P 高清',
  },
  {
    id: 'douyin',
    name: '抖音',
    status: 'live',
    region: 'domestic',
    brand: '#FE2C55',
    example: 'v.douyin.com/…',
    blurb: '分享口令自动提取链接，下载无水印高清源文件（需配置浏览器 Cookies）',
  },
  {
    id: 'xiaohongshu',
    name: '小红书',
    status: 'live',
    region: 'domestic',
    brand: '#FF2442',
    example: 'xiaohongshu.com/explore/…',
    blurb: '支持携带 xsec_token 的视频笔记与 xhslink 短链，下载原画视频',
  },
  {
    id: 'kuaishou',
    name: '快手',
    status: 'soon',
    region: 'domestic',
    brand: '#FF4906',
    example: 'v.kuaishou.com/…',
    blurb: '快手网页端启用滑块验证且 yt-dlp 暂无内置提取器，后续版本适配',
  },
  {
    id: 'weibo',
    name: '微博',
    status: 'live',
    region: 'domestic',
    brand: '#E6162D',
    example: 'weibo.com/tv/show/…',
    blurb: '微博视频号、秒拍与正文内嵌高清视频',
  },
  {
    id: 'ixigua',
    name: '西瓜视频',
    status: 'live',
    region: 'domestic',
    brand: '#FE3F4E',
    example: 'ixigua.com/…',
    blurb: '西瓜视频与今日头条长短视频高清解析',
  },
  {
    id: 'acfun',
    name: 'AcFun',
    status: 'live',
    region: 'domestic',
    brand: '#FD4C5D',
    example: 'acfun.cn/v/ac…',
    blurb: 'A 站 UP 主投稿视频与分 P 弹幕稿件',
  },
  {
    id: 'zhihu',
    name: '知乎视频',
    status: 'live',
    region: 'domestic',
    brand: '#0066FF',
    example: 'zhihu.com/zvideo/…',
    blurb: '知乎回答内嵌视频、专栏与想法原片提取',
  },
  {
    id: 'douyu',
    name: '斗鱼',
    status: 'live',
    region: 'domestic',
    brand: '#FF5D23',
    example: 'v.douyu.com/show/…',
    blurb: '斗鱼直播切片、赛事录像与鱼吧回放',
  },
  {
    id: 'huya',
    name: '虎牙',
    status: 'live',
    region: 'domestic',
    brand: '#FF9600',
    example: 'v.huya.com/play/…',
    blurb: '虎牙高光回放与主播录像高清下载',
  },
  {
    id: 'xiaoyuzhou',
    name: '小宇宙播客',
    status: 'live',
    region: 'domestic',
    brand: '#36C6D3',
    example: 'xiaoyuzhoufm.com/episode/…',
    blurb: '中文播客单集 M4A/MP3 原声音频直取',
  },
  {
    id: 'netease',
    name: '网易云 MV/电台',
    status: 'live',
    region: 'domestic',
    brand: '#E60026',
    example: 'music.163.com/#/mv?id=…',
    blurb: '网易云音乐 MV、视频与播客声音节目提取',
  },
  // ——— 海外主流平台（默认智能走代理） ———
  {
    id: 'youtube',
    name: 'YouTube',
    status: 'live',
    region: 'overseas',
    brand: '#FF0033',
    example: 'youtube.com/watch?v=…',
    blurb: 'Shorts、标准视频与播放列表，最高 1080P/60fps',
  },
  {
    id: 'x',
    name: 'X (Twitter)',
    status: 'live',
    region: 'overseas',
    brand: '#E7E9EA',
    example: 'x.com/用户/status/…',
    blurb: '推文内高清视频与动图流合并',
  },
  {
    id: 'tiktok',
    name: 'TikTok',
    status: 'live',
    region: 'overseas',
    brand: '#25F4EE',
    example: 'tiktok.com/@用户/video/…',
    blurb: '国际版抖音原画视频与短链解析',
  },
  {
    id: 'instagram',
    name: 'Instagram',
    status: 'live',
    region: 'overseas',
    brand: '#E4405F',
    example: 'instagram.com/reel/…',
    blurb: 'Reels 短视频与帖子视频原片下载',
  },
  {
    id: 'reddit',
    name: 'Reddit',
    status: 'live',
    region: 'overseas',
    brand: '#FF4500',
    example: 'reddit.com/r/…/comments/…',
    blurb: '自动合并 v.redd.it 分离音视频轨道（部分节点需配合 Cookies）',
  },
  {
    id: 'twitch',
    name: 'Twitch',
    status: 'live',
    region: 'overseas',
    brand: '#9146FF',
    example: 'clips.twitch.tv/…',
    blurb: '直播回放 VOD 与高光剪辑 Clip',
  },
  {
    id: 'kick',
    name: 'Kick',
    status: 'live',
    region: 'overseas',
    brand: '#53FC18',
    example: 'kick.com/主播/videos/…',
    blurb: '海外直播平台回放 VOD 与切片剪辑',
  },
  {
    id: 'tumblr',
    name: 'Tumblr',
    status: 'live',
    region: 'overseas',
    brand: '#36465D',
    example: 'tumblr.com/博客名/…',
    blurb: 'Tumblr 帖子内嵌高清视频与动图媒体',
  },
  {
    id: 'vimeo',
    name: 'Vimeo',
    status: 'live',
    region: 'overseas',
    brand: '#1AB7EA',
    example: 'vimeo.com/…',
    blurb: '自动切换播放器直链提取公开视频，免登录直接下载高清片源',
  },
  {
    id: 'facebook',
    name: 'Facebook',
    status: 'live',
    region: 'overseas',
    brand: '#1877F2',
    example: 'fb.watch/…',
    blurb: '公开动态、Reels 与 Watch 视频（登录墙内容需配置 Cookies）',
  },
  {
    id: 'pinterest',
    name: 'Pinterest',
    status: 'live',
    region: 'overseas',
    brand: '#E60023',
    example: 'pinterest.com/pin/…',
    blurb: '设计师灵感视频 Pin 与动图高清无水印保存',
  },
  {
    id: 'threads',
    name: 'Threads',
    status: 'live',
    region: 'overseas',
    brand: '#F3F5F7',
    example: 'threads.net/@用户/post/…',
    blurb: 'Meta Threads 串文内嵌高清视频与实况',
  },
  {
    id: 'bluesky',
    name: 'Bluesky',
    status: 'live',
    region: 'overseas',
    brand: '#0085FF',
    example: 'bsky.app/profile/…/post/…',
    blurb: '去中心化社交网络 Bluesky 视频动态下载',
  },
  {
    id: 'soundcloud',
    name: 'SoundCloud',
    status: 'live',
    region: 'overseas',
    brand: '#FF5500',
    example: 'soundcloud.com/…',
    blurb: '独立音乐人单曲、DJ Set 与播客原声流提取',
  },
  {
    id: 'dailymotion',
    name: 'Dailymotion',
    status: 'live',
    region: 'overseas',
    brand: '#00AAFF',
    example: 'dailymotion.com/video/…',
    blurb: '欧洲主流影视资讯站点多清晰度下载',
  },
  {
    id: 'niconico',
    name: 'Niconico',
    status: 'live',
    region: 'overseas',
    brand: '#252525',
    example: 'nicovideo.jp/watch/sm…',
    blurb: '日本 N 站动画、VOCALOID 与二次元投稿视频',
  },
  {
    id: 'direct',
    name: '标准媒体直链',
    status: 'live',
    region: 'domestic',
    brand: '#3CCF91',
    example: 'https://nas.local/demo.mp4',
    blurb: '支持个人 NAS、对象存储与标准 .mp4/.mov/.webm/.m3u8 直链',
  },
  {
    id: 'local',
    name: '本地视频',
    status: 'live',
    region: 'domestic',
    brand: '#5EA2FF',
    example: '手机相册 / 本地硬盘文件',
    blurb: '从本机相册或硬盘直接导入并高清即时预览',
  },
  {
    id: 'web',
    name: '通用网页站点',
    status: 'live',
    region: 'overseas',
    brand: '#3D8EFF',
    example: 'https://任意支持站点的视频页',
    blurb: '覆盖 yt-dlp 内置 1,800+ 海外与国内站点提取器',
  },
]

export const isDirectMediaUrl = (raw: string): boolean => {
  const clean = raw.trim().toLowerCase().split(/[?#]/)[0].replace(/\/+$/, '')
  return /^https?:\/\//.test(raw.trim().toLowerCase()) && /\.(mp4|m4v|mov|webm|mkv|m3u8)$/i.test(clean)
}

export const platformById = (id: PlatformId) => PLATFORMS.find((p) => p.id === id) ?? PLATFORMS[PLATFORMS.length - 1]

const INTL_PLATFORM_NAMES: Partial<Record<PlatformId, string>> = {
  bilibili: 'Bilibili',
  douyin: 'Douyin',
  xiaohongshu: 'Xiaohongshu',
  kuaishou: 'Kuaishou',
  weibo: 'Weibo',
  ixigua: 'Ixigua Video',
  zhihu: 'Zhihu Video',
  douyu: 'Douyu',
  huya: 'Huya',
  xiaoyuzhou: 'Xiaoyuzhou',
  netease: 'NetEase Music',
  direct: 'Direct Stream',
  local: 'Local Video',
  web: 'Web Video',
}

export function platformDisplayName(id: PlatformId, locale?: string): string {
  const def = platformById(id)
  if (!locale || locale.toLowerCase().startsWith('zh')) return def.name
  return INTL_PLATFORM_NAMES[id] ?? def.name
}
export const LIVE_PLATFORMS = PLATFORMS.filter((p) => p.status === 'live')
export const DOMESTIC_PLATFORMS = PLATFORMS.filter((p) => p.region === 'domestic')
export const OVERSEAS_PLATFORMS = PLATFORMS.filter((p) => p.region === 'overseas')
export const SOON_PLATFORMS = PLATFORMS.filter((p) => p.status === 'soon')

export const FEATURED_DOMESTIC_IDS: PlatformId[] = ['bilibili', 'douyin', 'xiaohongshu', 'weibo']
export const FEATURED_OVERSEAS_IDS: PlatformId[] = ['youtube', 'x', 'tiktok', 'instagram']

export const DOMESTIC_EXTERNAL_LIVE = LIVE_PLATFORMS.filter(
  (p) => p.region === 'domestic' && p.id !== 'direct' && p.id !== 'local',
)
export const OVERSEAS_EXTERNAL_LIVE = LIVE_PLATFORMS.filter(
  (p) => p.region === 'overseas' && p.id !== 'web',
)

export function isDomesticExternalPlatform(id: PlatformId): boolean {
  return id !== 'direct' && id !== 'local' && platformById(id).region === 'domestic'
}

export function isOverseasExternalPlatform(id: PlatformId): boolean {
  return id !== 'telegram' && platformById(id).region === 'overseas'
}

export type LinkKind = 'public' | 'private' | 'invite' | 'channel' | 'saved' | 'video' | 'unknown'

export interface DetectedLink {
  url: string
  platform: PlatformId | null
  kind: LinkKind
  supported: boolean
  label: string
  handle?: string
  msgId?: number
}

const TG_HTTP = /^(?:https?:\/\/)?(?:www\.)?(?:t|telegram)\.(?:me|dog)\/(.+)$/i

const KNOWN_BARE_PREFIXES = [
  't.me/',
  'telegram.me/',
  'telegram.dog/',
  'youtube.com/',
  'www.youtube.com/',
  'youtu.be/',
  'bilibili.com/',
  'www.bilibili.com/',
  'live.bilibili.com/',
  'b23.tv/',
  'bili2233.cn/',
  'douyin.com/',
  'www.douyin.com/',
  'v.douyin.com/',
  'iesdouyin.com/',
  'xiaohongshu.com/',
  'www.xiaohongshu.com/',
  'xhslink.com/',
  'kuaishou.com/',
  'v.kuaishou.com/',
  'weibo.com/',
  'weibo.cn/',
  'video.weibo.com/',
  'm.weibo.cn/',
  'ixigua.com/',
  'www.ixigua.com/',
  'toutiao.com/',
  'www.toutiao.com/',
  'acfun.cn/',
  'www.acfun.cn/',
  'zhihu.com/',
  'www.zhihu.com/',
  'douyu.com/',
  'v.douyu.com/',
  'huya.com/',
  'v.huya.com/',
  'xiaoyuzhoufm.com/',
  'www.xiaoyuzhoufm.com/',
  'music.163.com/',
  '163cn.tv/',
  'x.com/',
  'twitter.com/',
  'fxtwitter.com/',
  'vxtwitter.com/',
  'tiktok.com/',
  'www.tiktok.com/',
  'vt.tiktok.com/',
  'vm.tiktok.com/',
  'instagram.com/',
  'www.instagram.com/',
  'instagr.am/',
  'reddit.com/',
  'www.reddit.com/',
  'old.reddit.com/',
  'redd.it/',
  'v.redd.it/',
  'twitch.tv/',
  'clips.twitch.tv/',
  'kick.com/',
  'www.kick.com/',
  'tumblr.com/',
  'www.tumblr.com/',
  'vimeo.com/',
  'player.vimeo.com/',
  'facebook.com/',
  'www.facebook.com/',
  'm.facebook.com/',
  'fb.watch/',
  'pinterest.com/',
  'pin.it/',
  'threads.net/',
  'www.threads.net/',
  'bsky.app/',
  'soundcloud.com/',
  'dailymotion.com/',
  'dai.ly/',
  'nicovideo.jp/',
  'www.nicovideo.jp/',
  'nico.ms/',
]

export function detectLink(raw: string): DetectedLink {
  let url = raw.trim().replace(/^<|>$/g, '').replace(/[,.;!?)\]}]+$/, '')
  if (/^tg:\/\/saved$/i.test(url) || /^saved$/i.test(url)) {
    return { url, platform: 'telegram', kind: 'saved', supported: true, label: '我的收藏夹 (Saved Messages)' }
  }
  if (url.toLowerCase().startsWith('tg://')) {
    const rest = url.slice(5).split('#')[0]
    const [act, q = ''] = rest.split('?')
    const sp = new URLSearchParams(q)
    const rawComment = sp.get('comment')
    const validComment = rawComment && /^\d+$/.test(rawComment) && Number(rawComment) > 0 ? Number(rawComment) : undefined
    const commentSuffix = validComment ? ` · 评论 ${validComment}` : ''
    if (act === 'resolve' && sp.get('domain') && sp.get('post')) {
      return {
        url,
        platform: 'telegram',
        kind: 'public',
        supported: true,
        label: `公开频道 @${sp.get('domain')} · 消息 ${sp.get('post')}${commentSuffix}`,
        handle: `@${sp.get('domain')}`,
        msgId: validComment ?? Number(sp.get('post')),
      }
    }
    if (act === 'privatepost' && sp.get('channel') && sp.get('post')) {
      const thread = sp.get('thread')
      const threadSuffix = thread && /^\d+$/.test(thread) && Number(thread) > 0 ? ` · 话题 ${thread}` : ''
      return {
        url,
        platform: 'telegram',
        kind: 'private',
        supported: true,
        label: `私密群组 c/${sp.get('channel')}${threadSuffix} · 消息 ${sp.get('post')}${commentSuffix}`,
        handle: `c/${sp.get('channel')}`,
        msgId: validComment ?? Number(sp.get('post')),
      }
    }
  }

  const tg = url.match(TG_HTTP)
  if (tg) {
    const noHash = tg[1].split('#')[0]
    const qIdx = noHash.indexOf('?')
    const qsp = new URLSearchParams(qIdx >= 0 ? noHash.slice(qIdx + 1) : '')
    const rawComment = qsp.get('comment')
    const validComment = rawComment && /^\d+$/.test(rawComment) && Number(rawComment) > 0 ? Number(rawComment) : undefined
    const commentSuffix = validComment ? ` · 评论 ${validComment}` : ''
    const path = noHash.slice(0, qIdx >= 0 ? qIdx : noHash.length)
    let r: RegExpMatchArray | null
    if ((r = path.match(/^c\/(\d+)\/(\d+)\/(\d+)\/?$/))) {
      return {
        url,
        platform: 'telegram',
        kind: 'private',
        supported: true,
        label: `私密话题群 c/${r[1]} · 话题 ${r[2]} · 消息 ${r[3]}${commentSuffix}`,
        handle: `c/${r[1]}`,
        msgId: validComment ?? Number(r[3]),
      }
    }
    if ((r = path.match(/^c\/(\d+)\/(\d+)\/?$/))) {
      return {
        url,
        platform: 'telegram',
        kind: 'private',
        supported: true,
        label: `私密群组 c/${r[1]} · 消息 ${r[2]}${commentSuffix}`,
        handle: `c/${r[1]}`,
        msgId: validComment ?? Number(r[2]),
      }
    }
    if ((r = path.match(/^(?:\+|joinchat\/)([\w-]+)/))) {
      return { url, platform: 'telegram', kind: 'invite', supported: true, label: '群组邀请链接' }
    }
    if ((r = path.match(/^s\/([a-zA-Z][\w]{3,31})\/(\d+)\/?$/))) {
      return {
        url,
        platform: 'telegram',
        kind: 'public',
        supported: true,
        label: `公开频道 @${r[1]} · 消息 ${r[2]}${commentSuffix}`,
        handle: `@${r[1]}`,
        msgId: validComment ?? Number(r[2]),
      }
    }
    if ((r = path.match(/^([a-zA-Z][\w]{3,31})\/(\d+)\/?$/))) {
      return {
        url,
        platform: 'telegram',
        kind: 'public',
        supported: true,
        label: `公开频道 @${r[1]} · 消息 ${r[2]}${commentSuffix}`,
        handle: `@${r[1]}`,
        msgId: validComment ?? Number(r[2]),
      }
    }
    if ((r = path.match(/^([a-zA-Z][\w]{3,31})\/?$/))) {
      return { url, platform: 'telegram', kind: 'channel', supported: false, label: `频道主页 @${r[1]}`, handle: `@${r[1]}` }
    }
    return { url, platform: 'telegram', kind: 'unknown', supported: false, label: '无法识别的 Telegram 链接' }
  }

  const lower = url.toLowerCase()
  if (!/^https?:\/\//i.test(url) && KNOWN_BARE_PREFIXES.some((p) => lower.startsWith(p))) {
    url = `https://${url}`
  }

  const matchers: [PlatformId, RegExp][] = [
    ['bilibili', /(?:bilibili\.com|b23\.tv|bili2233\.cn)\//i],
    ['douyin', /(?:douyin\.com|iesdouyin\.com)\//i],
    ['xiaohongshu', /(?:xiaohongshu\.com|xhslink\.com)\//i],
    ['kuaishou', /(?:kuaishou\.com|chenzhongtech\.com)\//i],
    ['weibo', /(?:weibo\.com|weibo\.cn)\//i],
    ['ixigua', /(?:ixigua\.com|toutiao\.com)\//i],
    ['acfun', /acfun\.cn\//i],
    ['zhihu', /zhihu\.com\//i],
    ['douyu', /douyu\.com\//i],
    ['huya', /huya\.com\//i],
    ['xiaoyuzhou', /xiaoyuzhoufm\.com\//i],
    ['netease', /(?:music\.163\.com|163cn\.tv)\//i],
    ['youtube', /(?:youtube\.com|youtu\.be)\//i],
    ['x', /(?:^|\/\/|\.)(?:x|twitter|fxtwitter|vxtwitter|twimg)\.com\//i],
    ['tiktok', /tiktok\.com\//i],
    ['instagram', /(?:instagram\.com|instagr\.am)\//i],
    ['reddit', /(?:reddit\.com|redd\.it|v\.redd\.it)\//i],
    ['twitch', /twitch\.tv\//i],
    ['kick', /kick\.com\//i],
    ['tumblr', /tumblr\.com\//i],
    ['vimeo', /vimeo\.com\//i],
    ['facebook', /(?:facebook\.com|fb\.watch)\//i],
    ['pinterest', /(?:pinterest\.com|pin\.it)\//i],
    ['threads', /threads\.(?:net|com)\//i],
    ['bluesky', /bsky\.app\//i],
    ['soundcloud', /soundcloud\.com\//i],
    ['dailymotion', /(?:dailymotion\.com|dai\.ly)\//i],
    ['niconico', /(?:nicovideo\.jp|nico\.ms)\//i],
  ]
  for (const [id, re] of matchers) {
    if (re.test(url)) {
      const def = platformById(id)
      const routeHint = def.region === 'domestic' ? '国内直连' : '代理/直连'
      return {
        url,
        platform: id,
        kind: 'video',
        supported: true,
        label: `${def.name} 视频 (${routeHint})`,
      }
    }
  }

  if (
    /\.(?:jpe?g|png|webp|gif|bmp|avif|heic|heif)(?:[?#].*)?$/i.test(url) ||
    /pbs\.twimg\.com\/media\/.+format=(?:jpg|jpeg|png|webp)/i.test(url)
  ) {
    const isX = /twimg\.com\//i.test(url)
    return {
      url,
      platform: isX ? 'x' : 'web',
      kind: 'video',
      supported: true,
      label: isX ? 'X / Twitter 图片直链' : '图片直链 (JPG / PNG / WebP / GIF)',
    }
  }

  if (/^https?:\/\/[a-z0-9.-]+\.[a-z]{2,}\/.+/i.test(url)) {
    return { url, platform: 'web', kind: 'video', supported: true, label: '通用网页视频 / 图片 (1,800+ 站点)' }
  }

  return { url, platform: null, kind: 'unknown', supported: false, label: '无法识别的链接' }
}

/**
 * Supports raw URLs as well as Chinese share copy (e.g. Douyin / Xiaohongshu share text with embedded https://... links).
 */
export function detectLinks(text: string): DetectedLink[] {
  const trimmed = text.trim()
  if (!trimmed) return []

  const results: DetectedLink[] = []
  const seen = new Set<string>()
  const push = (cand: string) => {
    const item = detectLink(cand)
    if (!seen.has(item.url)) {
      seen.add(item.url)
      results.push(item)
    }
  }

  const embedded = trimmed.match(/(?:https?:\/\/[^\s"'<>[\]`^，。！？、；：（）【】]+|tg:\/\/[^\s"'<>[\]`^]+|(?:www\.)?(?:t|telegram)\.(?:me|dog)\/[^\s"'<>[\]`^]+)/gi)
  if (embedded?.length) {
    for (const url of embedded) push(url)
    return results
  }

  for (const tok of trimmed.split(/[\s,，;；]+/).filter(Boolean)) {
    push(tok)
  }
  return results
}

export const SOURCE_KIND_LABEL: Record<SourceKind, string> = {
  channel: '公开频道',
  group: '私密群组',
  saved: '收藏夹',
  chat: '私聊',
}

const SOURCE_KIND_LABEL_EN: Record<SourceKind, string> = {
  channel: 'Channel',
  group: 'Private Group',
  saved: 'Saved Messages',
  chat: 'Direct Chat',
}

export function sourceKindLabel(kind: SourceKind, locale?: string): string {
  if (!locale || locale.toLowerCase().startsWith('zh')) return SOURCE_KIND_LABEL[kind]
  return SOURCE_KIND_LABEL_EN[kind]
}

export const DC_LOCATION: Record<number, string> = {
  1: '迈阿密',
  2: '阿姆斯特丹',
  3: '迈阿密',
  4: '阿姆斯特丹',
  5: '新加坡',
}

const DC_LOCATION_EN: Record<number, string> = {
  1: 'Miami',
  2: 'Amsterdam',
  3: 'Miami',
  4: 'Amsterdam',
  5: 'Singapore',
}

export function dcLocationLabel(dc: number, locale?: string): string {
  if (!locale || locale.toLowerCase().startsWith('zh')) return DC_LOCATION[dc] ?? '云节点'
  return DC_LOCATION_EN[dc] ?? 'Cloud Node'
}

export const EXAMPLE_LINKS = [
  { id: 'telegram' as const, label: 'Telegram', shortUrl: 't.me/Telegram/441', url: 'https://t.me/Telegram/441' },
  { id: 'bilibili' as const, label: '哔哩哔哩', shortUrl: 'bilibili.com/BV1xx…', url: 'https://www.bilibili.com/video/BV1xx411c7mD' },
  { id: 'youtube' as const, label: 'YouTube', shortUrl: 'youtu.be/jNQXAC…', url: 'https://www.youtube.com/watch?v=jNQXAC9IVRw' },
]

export function exampleLinks(locale?: string) {
  if (!locale || locale.toLowerCase().startsWith('zh')) return EXAMPLE_LINKS
  return EXAMPLE_LINKS.map((item) => (item.label === '哔哩哔哩' ? { ...item, label: 'Bilibili' } : item))
}

/** Simplified crisp brand glyphs, drawn in-house so every domestic & overseas platform renders cleanly offline. */
export function PlatformGlyph({
  id,
  size = 16,
  muted,
  className,
}: {
  id: PlatformId
  size?: number
  muted?: boolean
  className?: string
}) {
  const cls = cn('shrink-0', muted && 'opacity-45 grayscale', className)
  switch (id) {
    case 'telegram':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="12" fill="#2AABEE" />
          <path
            fill="#fff"
            d="M5.43 11.88c3.5-1.52 5.83-2.53 7-3.02 3.33-1.39 4.03-1.63 4.48-1.64.1 0 .32.02.47.14.12.1.15.23.17.33.02.1.04.31.02.47-.18 1.9-.96 6.51-1.36 8.63-.17.9-.5 1.2-.82 1.23-.7.06-1.23-.46-1.9-.9-1.06-.69-1.65-1.12-2.68-1.8-1.19-.78-.42-1.21.26-1.91.18-.18 3.25-2.98 3.31-3.23.01-.03.01-.15-.06-.21-.07-.06-.17-.04-.25-.02-.11.02-1.79 1.14-5.06 3.35-.48.33-.91.49-1.3.48-.43-.01-1.25-.24-1.87-.44-.75-.24-1.35-.37-1.3-.79.03-.22.33-.44.89-.67Z"
          />
        </svg>
      )
    case 'bilibili':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FB7299" />
          <g fill="none" stroke="#fff" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
            <path d="M8.6 5.2l1.9 2M15.4 5.2l-1.9 2" />
            <rect x="4.6" y="7.4" width="14.8" height="11" rx="2.8" />
            <path d="M9.3 11.6v1.8M14.7 11.6v1.8" />
          </g>
        </svg>
      )
    case 'douyin': {
      const d = 'M12.6 5.6v8.7a2.6 2.6 0 1 1-2.6-2.6M12.6 5.6c.3 2 1.7 3.4 3.8 3.6'
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#121318" />
          <g fill="none" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d={d} stroke="#25F4EE" transform="translate(-0.7 -0.5)" />
            <path d={d} stroke="#FE2C55" transform="translate(0.7 0.5)" />
            <path d={d} stroke="#fff" />
          </g>
        </svg>
      )
    }
    case 'xiaohongshu':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FF2442" />
          <path d="M7.5 6.8h9a1.4 1.4 0 0 1 1.4 1.4v7.6a1.4 1.4 0 0 1-1.4 1.4h-9a1.4 1.4 0 0 1-1.4-1.4V8.2a1.4 1.4 0 0 1 1.4-1.4Z" fill="none" stroke="#fff" strokeWidth="1.7" />
          <path d="M9.6 10.2h4.8M9.6 13.6h3.2" stroke="#fff" strokeWidth="1.8" strokeLinecap="round" />
        </svg>
      )
    case 'kuaishou':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FF4906" />
          <circle cx="9.2" cy="12.5" r="3.4" fill="none" stroke="#fff" strokeWidth="1.8" />
          <path d="M13 11.4l4.6-2.4v7L13 13.6z" fill="#fff" />
        </svg>
      )
    case 'weibo':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#E6162D" />
          <ellipse cx="11.2" cy="14.1" rx="5.5" ry="3.7" fill="none" stroke="#fff" strokeWidth="1.7" />
          <circle cx="11.2" cy="14.1" r="1.4" fill="#fff" />
          <path d="M14.5 7.4a4.2 4.2 0 0 1 3.7 3.7M14.2 9.4a2.2 2.2 0 0 1 2 2" fill="none" stroke="#fff" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      )
    case 'ixigua':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FE3F4E" />
          <path d="M6.4 12.2a5.8 5.8 0 0 0 11.2 0Z" fill="#fff" fillOpacity="0.22" stroke="#fff" strokeWidth="1.6" strokeLinejoin="round" />
          <path d="M10.4 7.6v3.4L13.5 9.3z" fill="#fff" />
        </svg>
      )
    case 'acfun':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FD4C5D" />
          <path d="M7.2 16.5L10.3 7.5h1.5l3 9M8.3 13.6h5.4M16.2 11.3a2.4 2.4 0 1 0 0 4.4" fill="none" stroke="#fff" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )
    case 'youtube':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect x="0.5" y="4" width="23" height="16" rx="5" fill="#FF0033" />
          <path d="M9.75 8.6v6.8L15.6 12z" fill="#fff" />
        </svg>
      )
    case 'x':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="#0E0F12" stroke="rgba(255,255,255,0.18)" />
          <path d="M6.8 6.5h3.1l7.3 11h-3.1z" fill="#fff" />
          <path d="M17 6.5l-4.3 4.9M11.3 13 7 17.5" stroke="#fff" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      )
    case 'tiktok': {
      const d = 'M12.6 5.6v8.7a2.6 2.6 0 1 1-2.6-2.6M12.6 5.6c.3 2 1.7 3.4 3.8 3.6'
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#0B0C10" stroke="rgba(37,244,238,0.35)" />
          <g fill="none" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
            <path d={d} stroke="#25F4EE" transform="translate(-0.7 -0.5)" />
            <path d={d} stroke="#FE2C55" transform="translate(0.7 0.5)" />
            <path d={d} stroke="#fff" />
          </g>
        </svg>
      )
    }
    case 'instagram':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <defs>
            <linearGradient id="ig-g" x1="0" y1="24" x2="24" y2="0" gradientUnits="userSpaceOnUse">
              <stop offset="0" stopColor="#F58529" />
              <stop offset="0.5" stopColor="#DD2A7B" />
              <stop offset="1" stopColor="#515BD4" />
            </linearGradient>
          </defs>
          <rect width="24" height="24" rx="6.5" fill="url(#ig-g)" />
          <rect x="5.5" y="5.5" width="13" height="13" rx="3.8" fill="none" stroke="#fff" strokeWidth="1.7" />
          <circle cx="12" cy="12" r="3.1" fill="none" stroke="#fff" strokeWidth="1.7" />
          <circle cx="15.7" cy="8.3" r="0.9" fill="#fff" />
        </svg>
      )
    case 'reddit':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="12" fill="#FF4500" />
          <ellipse cx="12" cy="13.5" rx="6" ry="4.2" fill="#fff" />
          <circle cx="9.8" cy="13.2" r="1" fill="#FF4500" />
          <circle cx="14.2" cy="13.2" r="1" fill="#FF4500" />
          <path d="M12 9.3l1.1-3.2 2.4.6" fill="none" stroke="#fff" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="16.2" cy="6.8" r="1" fill="#fff" />
        </svg>
      )
    case 'twitch':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#9146FF" />
          <path d="M6.8 6h11v8.2l-3.2 3.2h-2.5l-2 2v-2H6.8z" fill="#fff" />
          <path d="M11 9.2v3.3M14.5 9.2v3.3" stroke="#9146FF" strokeWidth="1.7" strokeLinecap="round" />
        </svg>
      )
    case 'kick':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#0B0E0F" stroke="rgba(83,252,24,0.35)" />
          <path d="M7 5.5h3.5v4.8l3.7-4.8h4.2l-4.5 5.6 4.8 7.4h-4.3l-3.3-5.2-.6.7v4.5H7z" fill="#53FC18" />
        </svg>
      )
    case 'tumblr':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#36465D" />
          <path d="M14.9 18.2c-.5.2-1.2.4-2 .4-2.1 0-3.1-1.1-3.1-3.2V11H8.1V8.9c1.9-.7 2.8-2.1 3-3.7h2.1v3.4h2.5V11h-2.5v3.7c0 1.1.5 1.5 1.4 1.5.4 0 .8-.1 1.2-.2z" fill="#fff" />
        </svg>
      )
    case 'vimeo':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#1AB7EA" />
          <path d="M6.2 10c1.2-1.7 2.8-2.6 3.7-2 1 .6 1.2 4.6 2 5.9.5.8 1.8-.8 2.8-2.6.8-1.4.4-2.2-.8-1.8.6-2 2.5-2.6 3.5-1.4 1.1 1.3-.3 4.8-2.6 7.5-1.9 2.2-3.3 2.7-4.4 1.5-1.2-1.3-1.6-4.8-2.5-6.1-.5-.8-1.1-.4-1.7 0Z" fill="#fff" />
        </svg>
      )
    case 'facebook':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="12" fill="#1877F2" />
          <path d="M15.4 12.6l.5-3.1h-3v-2c0-.9.4-1.7 1.8-1.7H16V3.2s-1.2-.2-2.4-.2c-2.5 0-4.1 1.5-4.1 4.2v2.3H6.8v3.1h2.7V21h3.4v-8.4h2.5Z" fill="#fff" />
        </svg>
      )
    case 'zhihu':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#0066FF" />
          <path d="M5.5 8h5.6M8.3 6.2v10.2M5.4 12.2h5.8M8.3 12.2l-2.6 4.4M8.3 12.2l2.4 2.4M13.5 7.4h4.8v9h-4.8z" fill="none" stroke="#fff" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )
    case 'douyu':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FF5D23" />
          <path d="M5.6 12c2.2-3.4 6.6-4.2 10.2-1.8L18.6 8v8l-2.8-2.2C12.2 16.2 7.8 15.4 5.6 12Z" fill="#fff" />
          <circle cx="10.2" cy="11.4" r="1.1" fill="#FF5D23" />
        </svg>
      )
    case 'huya':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FF9600" />
          <path d="M6.5 9.2L8.8 6l2.2 2.4h2L15.2 6l2.3 3.2v6.6a2.8 2.8 0 0 1-2.8 2.8H9.3a2.8 2.8 0 0 1-2.8-2.8Z" fill="#fff" />
          <circle cx="10" cy="12.4" r="1.1" fill="#FF9600" />
          <circle cx="14" cy="12.4" r="1.1" fill="#FF9600" />
        </svg>
      )
    case 'xiaoyuzhou':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#13252C" stroke="#36C6D3" strokeWidth="1.3" />
          <circle cx="12" cy="12" r="4.1" fill="#36C6D3" />
          <ellipse cx="12" cy="12" rx="8.2" ry="3.1" transform="rotate(-24 12 12)" fill="none" stroke="#fff" strokeWidth="1.6" />
        </svg>
      )
    case 'netease':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="12" fill="#E60026" />
          <path d="M14.2 6.8c1.5.5 2.4 1.8 2 3.3-.6 2.5-2.6 6.2-5.4 5.6-2.4-.5-3.4-3-2.5-5.3 1.1-2.7 4.4-3.7 6.8-2" fill="none" stroke="#fff" strokeWidth="1.8" strokeLinecap="round" />
          <circle cx="11.6" cy="12.4" r="1.6" fill="#fff" />
        </svg>
      )
    case 'pinterest':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="12" fill="#E60023" />
          <path d="M10.4 18.8l1.1-4.5c-.3-.6-.4-1.3-.4-2 0-1.9 1.1-3.3 2.5-3.3 1.2 0 1.7.9 1.7 1.9 0 1.2-.8 3-1.2 4.6-.3 1.3.7 2.4 2 2.4 2.4 0 4.2-2.5 4.2-6.1 0-3.2-2.3-5.4-5.6-5.4-3.8 0-6.1 2.9-6.1 5.8 0 1.2.4 2.4 1 3.1" fill="none" stroke="#fff" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
      )
    case 'threads':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="#101114" stroke="rgba(255,255,255,0.22)" />
          <path d="M15.4 11.8c2 .7 2.6 2.9 1.2 4.5-1.5 1.7-4.8 2-7 .6-2.4-1.5-2.8-5.3-1.2-7.8 1.7-2.6 5.6-2.9 7.5-.7 1.2 1.4 1.3 3.6-.5 4.4-1.8.8-3.8-.2-3.7-2.1.1-1.6 1.8-2.4 3.2-1.5.7.5.9 1.4.5 2.6" fill="none" stroke="#fff" strokeWidth="1.65" strokeLinecap="round" />
        </svg>
      )
    case 'bluesky':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#0085FF" />
          <path d="M12 11.4C10.5 8.5 7.2 6.2 5.7 7c-1.4.8-.9 4.5-.4 5.6.5 1.2 2.2 1.5 3.6 1.3-2.2.4-2.9 2-1.6 3.5 1.5 1.7 3.5-.4 4.7-2.6 1.2 2.2 3.2 4.3 4.7 2.6 1.3-1.5.6-3.1-1.6-3.5 1.4.2 3.1-.1 3.6-1.3.5-1.1 1-4.8-.4-5.6-1.5-.8-4.8 1.5-6.3 4.4Z" fill="#fff" />
        </svg>
      )
    case 'soundcloud':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#FF5500" />
          <path d="M10.5 15.8h7.2a2.5 2.5 0 0 0 .3-5 3.8 3.8 0 0 0-7.4-.9v5.9Z" fill="#fff" />
          <path d="M6.2 12.2v3.6M8.3 10.6v5.2" stroke="#fff" strokeWidth="1.6" strokeLinecap="round" />
        </svg>
      )
    case 'dailymotion':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#00AAFF" />
          <path d="M15.6 5.8v12.2h-2.3v-1.1a3.6 3.6 0 1 1 0-5.4V5.8h2.3Zm-4.2 5.4a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6Z" fill="#fff" fillRule="evenodd" />
        </svg>
      )
    case 'niconico':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect x="0.5" y="0.5" width="23" height="23" rx="6.5" fill="#1D1E22" stroke="rgba(255,255,255,0.22)" />
          <path d="M9.2 4.8L11.4 7M14.8 4.8L12.6 7" stroke="#fff" strokeWidth="1.6" strokeLinecap="round" />
          <rect x="4.8" y="7.2" width="14.4" height="10.6" rx="2.2" fill="none" stroke="#fff" strokeWidth="1.65" />
          <circle cx="9.6" cy="11.8" r="1.1" fill="#fff" />
          <circle cx="14.4" cy="11.8" r="1.1" fill="#fff" />
          <path d="M9.6 15h4.8" stroke="#fff" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      )
    case 'direct':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#14332A" stroke="#3CCF91" strokeWidth="1.4" />
          <path d="M9.5 14.5l5-5M8 10.5l-1.5 1.5a3 3 0 1 0 4.2 4.2L12 15M16 13.5l1.5-1.5a3 3 0 1 0-4.2-4.2L12 9" fill="none" stroke="#3CCF91" strokeWidth="1.8" strokeLinecap="round" />
        </svg>
      )
    case 'local':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <rect width="24" height="24" rx="6.5" fill="#18263D" stroke="#5EA2FF" strokeWidth="1.4" />
          <path d="M5.5 8.5a2 2 0 0 1 2-2h3.2l1.6 1.8h4.2a2 2 0 0 1 2 2v5.7a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2Z" fill="none" stroke="#8DBDFF" strokeWidth="1.7" strokeLinejoin="round" />
          <path d="M10.8 11.4v3.8l3.2-1.9z" fill="#8DBDFF" />
        </svg>
      )
    case 'web':
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" className={cls} aria-hidden>
          <circle cx="12" cy="12" r="11" fill="#1E293B" stroke="#3D8EFF" strokeWidth="1.5" />
          <circle cx="12" cy="12" r="6.5" fill="none" stroke="#8DBDFF" strokeWidth="1.4" />
          <ellipse cx="12" cy="12" rx="3" ry="6.5" fill="none" stroke="#8DBDFF" strokeWidth="1.3" />
          <path d="M5.7 12h12.6" stroke="#8DBDFF" strokeWidth="1.3" />
        </svg>
      )
  }
}
