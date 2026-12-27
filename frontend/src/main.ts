import { createApp } from 'vue'
import '@fontsource/jetbrains-mono/400.css'
import '@fontsource/jetbrains-mono/400-italic.css'
import '@fontsource/jetbrains-mono/700.css'
import '@fontsource/jetbrains-mono/700-italic.css'
import '@xterm/xterm/css/xterm.css'
import App from './App.vue'
import RemoteTerminal from './components/RemoteTerminal.vue'
import { ensureTerminalFontLoaded } from './terminalFont'
import './style.scss'

createApp(location.pathname === '/remote' ? RemoteTerminal : App).mount('#app')
// 字体只做渐进增强，绝不阻塞首屏挂载；加载失败时仍使用系统等宽字体。
void ensureTerminalFontLoaded()
