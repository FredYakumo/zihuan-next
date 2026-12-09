<template>
  <t-layout class="composer-shell">
    <t-aside width="216px" class="composer-aside">
      <div class="brand">
        <img :src="logo" alt="紫幻">
        <div>
          Zihuan Composer
          <small>组件管理</small>
        </div>
      </div>
      <t-menu class="composer-menu" width="100%" :value="page" @change="changePage">
        <t-menu-item value="components">
          <template #icon><ServerIcon /></template>
          组件管理
        </t-menu-item>
        <t-menu-item value="environment">
          <template #icon><ControlPlatformIcon /></template>
          运行环境
        </t-menu-item>
      </t-menu>
      <div v-if="buildInfo" class="aside-footer">
        <span>Zihuan Composer · v{{ buildInfo.composer_version }}</span>
        <span
          class="aside-build-info"
          :title="`zihuan_next ${buildInfo.version} ${buildInfo.build_type}`"
        >
          zihuan_next {{ buildInfo.version }} {{ buildInfo.build_type }}
        </span>
      </div>
    </t-aside>

    <t-layout>
      <t-header class="composer-header">
        <t-breadcrumb>
          <t-breadcrumb-item>Composer</t-breadcrumb-item>
          <t-breadcrumb-item :class="{ 'breadcrumb-link': installVisible }" @click="closeInstall">
            {{ titles[page] }}
          </t-breadcrumb-item>
          <t-breadcrumb-item v-if="installVisible">添加组件</t-breadcrumb-item>
        </t-breadcrumb>
      </t-header>

      <t-content class="composer-content">
        <ComponentInstall
          v-if="installVisible"
          :api="api"
          @close="installVisible = false"
          @installed="result => guard(() => installed(result))"
        />
        <template v-else>
          <div class="page-heading">
            <div>
              <h1>{{ titles[page] }}</h1>
              <p v-if="descriptions[page]">{{ descriptions[page] }}</p>
            </div>
            <t-space>
              <t-button
                v-if="page === 'components'"
                variant="outline"
                @click="guard(() => openExport())"
              >
                <template #icon><DownloadIcon /></template>
                导出全部连接配置
              </t-button>
              <t-button variant="outline" :loading="loading" @click="guard(refreshPage)">
                <template #icon><RefreshIcon /></template>
                刷新
              </t-button>
              <t-button v-if="page === 'components'" theme="primary" @click="guard(openInstall)">
                <template #icon><AddIcon /></template>
                添加组件
              </t-button>
            </t-space>
          </div>

          <t-alert
            v-if="error"
            theme="error"
            :message="error"
            close
            class="page-alert"
            @close="error = ''"
          />

          <template v-if="page === 'components'">
            <t-card :bordered="false" class="deployment-settings">
              <div class="settings-fields">
                <label>
                  组件安装 stack 名称
                  <t-input
                    v-model="settings.stack_name"
                    :disabled="settingsLoading || settingsSaving"
                    placeholder="zihuan"
                    :maxlength="63"
                  />
                </label>
                <label>
                  组件数据持久化名称
                  <t-input
                    v-model="settings.persistence_name"
                    :disabled="settingsLoading || settingsSaving"
                    placeholder="zihuan-data"
                    :maxlength="63"
                  />
                </label>
                <t-button
                  theme="primary"
                  :disabled="settingsLoading"
                  :loading="settingsSaving"
                  @click="guard(saveSettings)"
                >
                  保存配置
                </t-button>
              </div>
            </t-card>

            <t-card :bordered="false" class="list-card">
              <div class="table-toolbar">
                <t-input v-model="keyword" placeholder="搜索组件名称或类型" clearable>
                  <template #prefix-icon><SearchIcon /></template>
                </t-input>
                <t-select v-model="statusFilter" :options="statusOptions" />
              </div>
              <t-table
                :data="filtered"
                :columns="columns"
                row-key="id"
                :loading="loading"
                hover
                stripe
              >
                <template #name="{ row }">
                  <div class="component-name">
                    <div class="component-icon"><ServerIcon /></div>
                    <div>
                      <strong>{{ row.name }}</strong>
                      <small>{{ names[row.component_type] || row.component_type }}</small>
                    </div>
                  </div>
                </template>
                <template #installation_method="{ row }">
                  <t-tag variant="light">
                    {{ methodNames[row.installation_method] || row.installation_method }}
                  </t-tag>
                </template>
                <template #status="{ row }">
                  <t-tag :theme="statusTheme(row.status)" variant="light">
                    {{ statuses[row.status] || row.status }}
                  </t-tag>
                </template>
                <template #actions="{ row }">
                  <div class="component-actions">
                    <t-button variant="text" @click="openDetails(row)">详情</t-button>
                    <t-button
                      v-if="configurable(row)"
                      variant="text"
                      @click="guard(() => openConfig(row))"
                    >
                      配置
                    </t-button>
                    <t-button
                      v-if="['installed', 'disabled'].includes(row.status)"
                      variant="text"
                      @click="guard(() => toggle(row))"
                    >
                      {{ row.status === 'installed' ? '停止' : '启动' }}
                    </t-button>
                    <t-button
                      v-if="row.status === 'installing'"
                      variant="text"
                      @click="guard(() => watchTask(row.extra_install_metadata.install_task_id))"
                    >
                      进度
                    </t-button>
                    <t-popconfirm
                      v-else
                      content="确认卸载此组件？Docker 数据卷会保留，其他安装方式的数据可能被删除。"
                      @confirm="guard(() => remove(row))"
                    >
                      <t-button variant="text" theme="danger">卸载</t-button>
                    </t-popconfirm>
                    <template v-if="row.connection_ids?.length">
                      <t-button variant="text" @click="guard(() => openExport(row))">
                        导出连接
                      </t-button>
                      <t-button variant="text" @click="guard(() => copyComponentConnections(row))">
                        复制 JSON
                      </t-button>
                    </template>
                    <t-button
                      v-if="row.extra_install_metadata?.install_command"
                      variant="text"
                      @click="guard(() => copyText(row.extra_install_metadata.install_command))"
                    >
                      复制命令
                    </t-button>
                  </div>
                </template>
                <template #empty>
                  <div class="empty-state">
                    <ServerIcon />
                    <h3>{{ components.length ? '没有匹配的组件' : '还没有安装组件' }}</h3>
                    <p>添加紫幻本体或所需的数据库、存储与 Bot 服务。</p>
                    <t-button v-if="!components.length" theme="primary" @click="guard(openInstall)">
                      <template #icon><AddIcon /></template>
                      添加第一个组件
                    </t-button>
                  </div>
                </template>
              </t-table>
            </t-card>
          </template>

          <t-loading v-else :loading="loading">
            <t-card title="系统环境" :bordered="false">
              <t-descriptions v-if="environment" bordered :column="2">
                <t-descriptions-item label="操作系统">
                  {{ environment.os_detail || environment.os }}
                </t-descriptions-item>
                <t-descriptions-item label="Docker">
                  <t-tag
                    :theme="environment.docker_available ? 'success' : 'default'"
                    variant="light"
                  >
                    {{ environment.docker_available ? '已安装' : '不可用' }}
                  </t-tag>
                </t-descriptions-item>
                <t-descriptions-item label="Docker Compose">
                  {{ environment.docker_compose_available ? '可用' : '不可用' }}
                </t-descriptions-item>
                <t-descriptions-item label="native 安装">
                  {{ environment.binary_install_available ? '可用' : '不可用' }}
                </t-descriptions-item>
                <t-descriptions-item label="编译器">
                  {{ environment.compiler_version || '未检测到' }}
                </t-descriptions-item>
                <t-descriptions-item label="代理">
                  {{
                    [environment.http_proxy, environment.socks5_proxy].filter(Boolean).join('、') ||
                    '未检测到'
                  }}
                </t-descriptions-item>
              </t-descriptions>
              <t-divider>本地服务检测</t-divider>
              <t-table :data="environment?.services || []" :columns="serviceColumns" row-key="service">
                <template #address="{ row }">
                  <button
                    v-if="row.detected"
                    type="button"
                    class="service-endpoint"
                    :title="`点击复制 ${row.address}`"
                    :aria-label="`复制连接地址 ${row.address}`"
                    @click="guard(() => copyText(row.address))"
                  >
                    <span class="service-endpoint-icon" aria-hidden="true">⧉</span>
                    <span class="service-endpoint-address">{{ row.address }}</span>
                  </button>
                  <span v-else class="service-endpoint-missing">未检测到</span>
                </template>
              </t-table>
            </t-card>

            <t-card title="下载代理" :bordered="false" class="deployment-settings">
              <t-radio-group
                v-model="proxyMode"
                :options="proxyModes"
                :disabled="settingsLoading || settingsSaving"
                @change="guard(changeProxyMode)"
              />
              <div v-if="proxyMode !== 'none'" class="settings-fields proxy-fields">
                <label>
                  代理地址
                  <t-input v-model="proxyHost" :disabled="settingsLoading || settingsSaving" placeholder="" />
                </label>
                <t-button
                  theme="primary"
                  :disabled="settingsLoading"
                  :loading="settingsSaving"
                  @click="guard(saveSettings)"
                >
                  保存配置
                </t-button>
              </div>
              <p v-if="detectedProxy">
                本机代理：
                <t-button theme="default" size="small" @click="proxyHost = stripScheme(detectedProxy)">
                  {{ detectedProxy }}
                </t-button>
              </p>
            </t-card>
          </t-loading>
        </template>
      </t-content>
    </t-layout>

    <t-dialog
      v-model:visible="exportVisible"
      :header="exportTitle"
      width="800px"
      :confirm-btn="null"
      :close-on-overlay-click="false"
    >
      <t-alert
        theme="info"
        message="可临时编辑本次导出的连接配置，修改不会写回组件。导出的 JSON 可在紫幻本体中导入。"
      />
      <div class="export-toolbar">
        <span>{{ exportEditing ? '编辑连接配置 JSON' : '连接配置 JSON' }}</span>
        <t-button variant="outline" @click="exportEditing = !exportEditing">
          {{ exportEditing ? '完成编辑' : '编辑连接配置' }}
        </t-button>
      </div>
      <t-alert v-if="exportError" theme="error" :message="exportError" />
      <t-textarea
        v-model="exportJson"
        class="yaml-editor export-editor"
        :readonly="!exportEditing"
        :autosize="{ minRows: 14, maxRows: 22 }"
        @change="exportError = ''"
      />
      <template #footer>
        <t-button variant="outline" @click="runExport('copy')">复制</t-button>
        <t-button theme="primary" @click="runExport('save')">保存为 JSON</t-button>
        <t-button variant="outline" @click="exportVisible = false">取消</t-button>
      </template>
    </t-dialog>

    <t-dialog v-model:visible="configVisible" header="组件配置" width="800px" :confirm-btn="null">
      <t-alert v-if="dialogError" theme="error" :message="dialogError" />
      <p class="config-path">{{ configPath }}</p>
      <t-textarea v-model="configYaml" class="yaml-editor" :autosize="{ minRows: 18, maxRows: 26 }" />
      <template #footer>
        <t-button variant="outline" @click="configVisible = false">取消</t-button>
        <t-button :loading="busy" variant="outline" @click="guard(() => saveConfig(false))">保存</t-button>
        <t-button theme="primary" :loading="busy" @click="guard(() => saveConfig(true))">
          保存并重新启动
        </t-button>
      </template>
    </t-dialog>

    <t-dialog
      v-model:visible="detailsVisible"
      :header="selected?.name || '组件详情'"
      width="800px"
      :confirm-btn="null"
      @close="stopLogin"
    >
      <t-alert v-if="dialogError" theme="error" :message="dialogError" />
      <t-descriptions v-if="selected" bordered :column="2">
        <t-descriptions-item label="组件">{{ names[selected.component_type] }}</t-descriptions-item>
        <t-descriptions-item label="版本">{{ selected.version }}</t-descriptions-item>
        <t-descriptions-item label="安装方式">
          {{ methodNames[selected.installation_method] }}
        </t-descriptions-item>
        <t-descriptions-item label="状态">{{ statuses[selected.status] }}</t-descriptions-item>
      </t-descriptions>
      <t-collapse class="details-metadata">
        <t-collapse-panel header="部署信息与配置" value="metadata">
          <pre>{{ JSON.stringify(selected, null, 2) }}</pre>
        </t-collapse-panel>
      </t-collapse>
      <template v-if="selected?.extra_install_metadata.install_command">
        <h4>安装命令</h4>
        <pre>{{ selected.extra_install_metadata.install_command }}</pre>
      </template>
      <div v-if="selected?.component_type === 'wechat_pad'" class="login-panel">
        <t-button @click="guard(requestQr)">获取微信登录二维码</t-button>
        <img v-if="qrImage" :src="qrImage" alt="微信登录二维码">
        <a v-if="qrLink" :href="qrLink" target="_blank" rel="noreferrer">打开登录链接</a>
        <p>{{ loginStatus }}</p>
      </div>
    </t-dialog>

    <t-dialog
      v-model:visible="progressVisible"
      header="任务进度"
      width="760px"
      :confirm-btn="null"
      cancel-btn="关闭"
    >
      <t-alert v-if="taskError" theme="error" :message="taskError" />
      <div class="task-console">
        <div v-if="!events.length" class="muted">等待任务启动…</div>
        <div v-for="(event, index) in events" :key="index" :class="event.status">
          <span>[{{ event.step }}]</span>
          {{ event.message }}
        </div>
      </div>
    </t-dialog>
  </t-layout>
</template>

<script setup lang="ts">
import {
  AddIcon,
  ControlPlatformIcon,
  DownloadIcon,
  RefreshIcon,
  SearchIcon,
  ServerIcon,
} from "tdesign-icons-vue-next";

import logo from "../src/assets/brand-icon.png";
import ComponentInstall from "./ComponentInstall.vue";
import { useComposerApp } from "./App";

const {
  api,
  buildInfo,
  busy,
  changePage,
  changeProxyMode,
  closeInstall,
  columns,
  components,
  configPath,
  configVisible,
  configYaml,
  configurable,
  copyComponentConnections,
  copyText,
  descriptions,
  detailsVisible,
  detectedProxy,
  dialogError,
  environment,
  error,
  events,
  exportEditing,
  exportError,
  exportJson,
  exportTitle,
  exportVisible,
  filtered,
  guard,
  installVisible,
  installed,
  keyword,
  loading,
  loginStatus,
  methodNames,
  names,
  openConfig,
  openDetails,
  openExport,
  openInstall,
  page,
  progressVisible,
  proxyHost,
  proxyMode,
  proxyModes,
  qrImage,
  qrLink,
  refreshPage,
  remove,
  requestQr,
  runExport,
  saveConfig,
  saveSettings,
  selected,
  serviceColumns,
  settings,
  settingsLoading,
  settingsSaving,
  statusFilter,
  statusOptions,
  statusTheme,
  statuses,
  stopLogin,
  stripScheme,
  taskError,
  titles,
  toggle,
  watchTask,
} = useComposerApp();
</script>

<style lang="scss" src="./App.scss"></style>
