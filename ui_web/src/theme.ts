import { theme as antdTheme } from 'antd'
import type { ThemeConfig } from 'antd'

export const FONT_FAMILY =
  "'Noto Sans SC', 'Segoe UI', 'Microsoft YaHei UI', 'PingFang SC', sans-serif"
export const MONO_FONT_FAMILY = "'Cascadia Mono', 'Cascadia Code', Consolas, monospace"

interface Palette {
  primary: string
  primaryButtonText: string
  success: string
  warning: string
  error: string
  bgLayout: string
  bgContainer: string
  bgElevated: string
  text: string
  textSecondary: string
  textTertiary: string
  border: string
  borderSecondary: string
  fillAlter: string
  fillTertiary: string
  fillQuaternary: string
  hoverBg: string
  menuText: string
  menuSelectedBg: string
  menuSelectedColor: string
  tableHeaderBg: string
}

const light: Palette = {
  primary: '#1f6feb',
  primaryButtonText: '#ffffff',
  success: '#2e9670',
  warning: '#c08a2c',
  error: '#cc5757',
  bgLayout: '#f5f5f5',
  bgContainer: '#ffffff',
  bgElevated: '#ffffff',
  text: '#1f2328',
  textSecondary: '#667085',
  textTertiary: '#98a2b3',
  border: '#d9dde3',
  borderSecondary: '#e8eaee',
  fillAlter: '#f2f3f5',
  fillTertiary: '#eceef1',
  fillQuaternary: '#f5f6f7',
  hoverBg: '#f1f3f6',
  menuText: '#3d4450',
  menuSelectedBg: '#e8f1fe',
  menuSelectedColor: '#1a5fd1',
  tableHeaderBg: '#f6f7f9',
}

const dark: Palette = {
  primary: '#5aa7ff',
  primaryButtonText: '#0a1420',
  success: '#58c895',
  warning: '#e0b05e',
  error: '#ef8780',
  bgLayout: '#17181a',
  bgContainer: '#1f2023',
  bgElevated: '#27282c',
  text: '#e8eaed',
  textSecondary: '#a9aeb8',
  textTertiary: '#7e8590',
  border: '#363a41',
  borderSecondary: '#2b2e34',
  fillAlter: '#26282c',
  fillTertiary: '#2b2e33',
  fillQuaternary: '#232528',
  hoverBg: '#2b2e34',
  menuText: '#b8bdc6',
  menuSelectedBg: '#1c2f4a',
  menuSelectedColor: '#88b7ff',
  tableHeaderBg: '#1a1b1e',
}

export function buildTheme(darkMode: boolean): ThemeConfig {
  const p = darkMode ? dark : light
  return {
    algorithm: darkMode ? antdTheme.darkAlgorithm : antdTheme.defaultAlgorithm,
    token: {
      colorPrimary: p.primary,
      colorInfo: p.primary,
      colorLink: p.primary,
      colorSuccess: p.success,
      colorWarning: p.warning,
      colorError: p.error,
      colorBgLayout: p.bgLayout,
      colorBgContainer: p.bgContainer,
      colorBgElevated: p.bgElevated,
      colorText: p.text,
      colorTextSecondary: p.textSecondary,
      colorTextTertiary: p.textTertiary,
      colorBorder: p.border,
      colorBorderSecondary: p.borderSecondary,
      colorFillAlter: p.fillAlter,
      colorFillTertiary: p.fillTertiary,
      colorFillQuaternary: p.fillQuaternary,
      colorBgSpotlight: darkMode ? '#34373d' : '#24272b',
      borderRadius: 8,
      fontFamily: FONT_FAMILY,
      fontSize: 13,
      fontSizeSM: 12,
      fontWeightStrong: 500,
    },
    components: {
      Layout: {
        headerBg: p.bgContainer,
        siderBg: p.bgContainer,
        bodyBg: p.bgLayout,
      },
      Menu: {
        itemBg: 'transparent',
        subMenuItemBg: 'transparent',
        itemColor: p.menuText,
        itemHoverColor: p.text,
        itemHoverBg: p.hoverBg,
        itemSelectedBg: p.menuSelectedBg,
        itemSelectedColor: p.menuSelectedColor,
        itemBorderRadius: 8,
      },
      Card: {
        headerBg: p.bgContainer,
        headerFontSize: 14,
      },
      Button: {
        primaryShadow: 'none',
        defaultShadow: 'none',
        dangerShadow: 'none',
        primaryColor: p.primaryButtonText,
      },
      Table: {
        headerBg: p.tableHeaderBg,
        headerColor: p.textSecondary,
        rowHoverBg: p.hoverBg,
        borderColor: p.borderSecondary,
      },
      Modal: {
        contentBg: p.bgElevated,
        headerBg: p.bgElevated,
      },
    },
  }
}
