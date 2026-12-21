<template>
  <section class="page data-explorer-detail-page">
    <AdminPageHeader v-if="!selectedService" :breadcrumbs="detailBreadcrumbs" />

    <t-card v-if="loadingService" bordered><div class="empty-state">加载数据源中…</div></t-card>
    <t-card v-else-if="unavailable" bordered><div class="empty-state">数据源不存在或未配置此检索能力。</div></t-card>
    <t-card v-else-if="service || library" bordered header-bordered>
      <template #title>
        <div class="service-card-title">
          <span class="service-name">{{ library?.name ?? service?.name }}</span>
          <t-tag variant="light">{{ service ? serviceTypeLabel(service.role_service_type.type) : library?.kind.type }}</t-tag>
        </div>
      </template>

      <template v-if="capability === 'messages'">
        <t-form class="search-form" layout="inline" @submit.prevent="searchMessages">
          <div class="message-filter-row">
            <t-form-item label="消息 ID"><t-input v-model="message.filters.message_id" clearable /></t-form-item>
            <t-form-item label="发送者"><t-input v-model="message.filters.sender_name" clearable /></t-form-item>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="发送者 ID"><t-input v-model="message.filters.sender_id" clearable /></t-form-item>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="群 ID"><t-input v-model="message.filters.group_id" clearable /></t-form-item>
          </div>
          <div class="message-content-row">
            <t-form-item class="message-content-field" label="内容">
              <t-textarea v-model="message.filters.content" clearable :autosize="{ minRows: 3, maxRows: 6 }" />
            </t-form-item>
            <t-button theme="primary" :loading="message.loading" @click="searchMessages">搜索</t-button>
          </div>
        </t-form>
        <t-table v-if="message.records.length" row-key="message_id" :data="message.records" :columns="messageColumns">
          <template #sender="{ row }"><div>{{ row.sender_name }}</div><div class="mono muted">{{ row.sender_id }}</div></template>
          <template #group="{ row }">{{ row.group_name || row.group_id || '-' }}</template>
          <template #content="{ row, rowIndex }">
            <div class="content-cell">
              <div class="content-body" :class="{ 'content-body--expanded': isMessageDetailOpen(String(rowIndex)) }">
                <template v-for="(segment, index) in contentSegments(row, String(rowIndex))" :key="index">
                  <span v-if="segment.type === 'text'">{{ segment.text }}</span>
                  <button
                    v-else-if="segment.type === 'image'"
                    type="button"
                    class="content-media"
                    :title="segment.media.name || segment.media.media_id"
                    @click="openMessageMedia(segment.media)"
                  >
                    <img
                      :src="segment.media.url"
                      :alt="segment.media.name || segment.media.media_id"
                      referrerpolicy="no-referrer"
                      loading="lazy"
                      @error="onMessageMediaError(segment.media.media_id)"
                    />
                  </button>
                  <template v-else>
                    <button
                      v-if="rowQuote(row, segment.quoteId)"
                      type="button"
                      class="content-quote-chip"
                      :title="quoteTitle(row.quote!)"
                      @click="toggleMessageQuote(String(rowIndex))"
                    >引用消息 {{ isMessageQuoteOpen(String(rowIndex)) ? "▴" : "▾" }}</button>
                    <span v-else>{{ segment.placeholder }}</span>
                    <span
                      v-if="row.quote && row.quote.message_id === segment.quoteId && isMessageQuoteOpen(String(rowIndex))"
                      class="content-quote"
                    >
                      <span class="content-quote-meta">{{ quoteMeta(row.quote) }}</span>
                      <span class="content-quote-body">
                        <template v-for="(qSegment, qIndex) in quoteSegments(row.quote)" :key="qIndex">
                          <span v-if="qSegment.type === 'text'">{{ qSegment.text }}</span>
                          <button
                            v-else
                            type="button"
                            class="content-media"
                            :title="qSegment.media.name || qSegment.media.media_id"
                            @click="openMessageMedia(qSegment.media)"
                          >
                            <img
                              :src="qSegment.media.url"
                              :alt="qSegment.media.name || qSegment.media.media_id"
                              referrerpolicy="no-referrer"
                              loading="lazy"
                              @error="onMessageMediaError(qSegment.media.media_id)"
                            />
                          </button>
                        </template>
                      </span>
                    </span>
                  </template>
                </template>
              </div>
            </div>
          </template>
          <template #detail="{ row, rowIndex }">
            <t-button
              v-if="hasMessageDetail(row)"
              variant="text"
              theme="primary"
              size="small"
              @click="toggleMessageDetail(String(rowIndex))"
            >{{ isMessageDetailOpen(String(rowIndex)) ? "收起" : "详情" }}</t-button>
          </template>
        </t-table>
        <div v-else-if="message.searched && !message.loading" class="empty-state">无匹配聊天记录。</div>
        <t-pagination v-if="message.total" class="pagination" :total="message.total" :current="message.page" :page-size="message.pageSize" :page-size-options="[20, 50, 100]" show-jumper @change="onMessagePaginationChange" />
        <Teleport to="body">
          <div
            v-if="previewMessageMedia"
            class="content-media-preview"
            @wheel="onPreviewWheel"
            @click.self="closeMessageMedia"
          >
            <button type="button" class="content-media-preview-close" title="关闭" @click="closeMessageMedia">
              <CloseIcon />
            </button>
            <img
              :src="previewMessageMedia.url"
              :alt="previewMessageMedia.name || previewMessageMedia.media_id"
              referrerpolicy="no-referrer"
              :style="previewBaseWidth ? { width: `${previewBaseWidth * previewScale}px` } : { maxWidth: '50vw', maxHeight: '65vh' }"
              @load="onPreviewLoad"
            />
          </div>
        </Teleport>
      </template>

      <template v-else-if="capability === 'memories'">
        <div class="search-form search-form--simple">
          <t-input v-model="memory.query" placeholder="搜索全部记忆：事实、人物、行为" clearable @enter="searchMemories" />
          <t-input-number v-model="memory.limit" :min="1" :max="50" title="最多返回的记忆总数" />
          <t-button theme="primary" :loading="memory.loading" @click="searchMemories">搜索</t-button>
          <t-button v-if="!library && memory.mutable" variant="outline" @click="mutateMemory('create')">新建记忆</t-button>
        </div>
        <div v-if="memory.items.length" class="memory-list">
          <article v-for="item in memory.items" :key="`${item.category}:${item.object_id}`" class="memory-item">
            <div class="memory-item-header">
              <strong>{{ item.category === 'person' ? item.preferred_name || item.name || item.qq_id : item.category === 'behavioral' ? '行为记忆' : item.key }}</strong>
              <span>
                <t-tag size="small" variant="light" :theme="item.category === 'concept' ? 'primary' : item.category === 'person' ? 'success' : 'warning'">{{ memoryCategoryOptions.find(option => option.value === item.category)?.label || item.category }}</t-tag>
                <t-tag v-for="kind in item.match_kinds" :key="kind" size="small" variant="light" :theme="kind === 'keyword' ? 'primary' : 'default'">{{ matchLabel(kind) }}</t-tag>
                <t-tag v-if="item.score != null" size="small" variant="light" theme="warning" title="RRF 排名融合分数，不是语义相似度或相关概率；完整昵称或标题匹配优先">排序分 {{ formatScore(item.score) }}</t-tag>
              </span>
            </div>
            <template v-if="item.category === 'person'">
              <p class="muted">QQ {{ item.qq_id }}<span v-if="item.name"> · {{ item.name }}</span></p>
              <p v-if="item.preferred_name">偏好称呼：{{ item.preferred_name }}</p>
              <p v-if="item.aliases?.length">别名：{{ item.aliases.join('、') }}</p>
              <p v-if="item.impression">印象：{{ item.impression }}</p>
              <p v-if="item.guideline">交往准则：{{ item.guideline }}</p>
            </template>
            <p v-else>{{ item.content }}</p>
            <div class="muted">级别 {{ item.access_level }} · 更新于 {{ item.updated_at }} · {{ item.backend }}</div>
            <div v-if="!library && item.mutable" class="memory-actions">
              <t-button variant="text" size="small" @click="mutateMemory('edit', item)">编辑</t-button>
              <t-button variant="text" theme="danger" size="small" @click="mutateMemory('delete', item)">删除</t-button>
            </div>
          </article>
        </div>
        <div v-else-if="memory.searched && !memory.loading" class="empty-state">无匹配记忆。</div>
        <t-dialog
          v-model:visible="memoryDialog.visible"
          :header="memoryDialog.mode === 'create' ? '新建记忆' : '编辑记忆'"
          :confirm-btn="{ content: '保存', loading: memoryDialog.saving }"
          cancel-btn="取消"
          width="560px"
          @confirm="submitMemoryDialog"
        >
          <t-form label-width="88px" @submit.prevent="submitMemoryDialog">
            <t-form-item label="记忆类别" required-mark>
              <t-select v-model="memoryDialog.form.category" :options="memoryCategoryOptions" :disabled="memoryDialog.mode === 'edit'" @change="memoryDialog.errors = { key: '', content: '', qq_id: '' }" />
            </t-form-item>
            <t-form-item label="访问级别"><t-input-number v-model="memoryDialog.form.access_level" :min="0" /></t-form-item>
            <t-form-item v-if="memoryDialog.form.category === 'concept'" label="起始时间"><t-input v-model="memoryDialog.form.starts_at" placeholder="RFC3339，留空使用当前时间" /></t-form-item>
            <template v-if="memoryDialog.form.category === 'person'">
              <t-form-item label="QQ ID" required-mark><t-input v-model="memoryDialog.form.qq_id" :disabled="memoryDialog.mode === 'edit'" :status="memoryDialog.errors.qq_id ? 'error' : undefined" :tips="memoryDialog.errors.qq_id" /></t-form-item>
              <t-form-item label="姓名"><t-input v-model="memoryDialog.form.name" /></t-form-item>
              <t-form-item label="偏好称呼"><t-input v-model="memoryDialog.form.preferred_name" /></t-form-item>
              <t-form-item label="别名"><t-input v-model="memoryDialog.form.aliases" placeholder="多个用英文逗号分隔" /></t-form-item>
              <t-form-item label="印象"><t-textarea v-model="memoryDialog.form.impression" /></t-form-item>
              <t-form-item label="交往准则"><t-textarea v-model="memoryDialog.form.guideline" /></t-form-item>
            </template>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="记忆标题" required-mark>
              <t-input :disabled="memoryDialog.mode === 'edit'" v-model="memoryDialog.form.key" :status="memoryDialog.errors.key ? 'error' : undefined" :tips="memoryDialog.errors.key" placeholder="记忆的标题" @change="memoryDialog.errors.key = ''" />
            </t-form-item>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="记忆内容" required-mark>
              <t-textarea v-model="memoryDialog.form.content" :autosize="{ minRows: 4, maxRows: 10 }" :status="memoryDialog.errors.content ? 'error' : undefined" :tips="memoryDialog.errors.content" placeholder="要记住的内容" />
            </t-form-item>
            <t-form-item v-if="memoryDialog.form.category === 'behavioral'" label="过期时间">
              <t-input v-model="memoryDialog.form.expires_at" placeholder="RFC3339 格式，留空默认两天" />
            </t-form-item>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="发送者 ID">
              <t-input :disabled="memoryDialog.mode === 'edit'" v-model="memoryDialog.form.sender_id_list" placeholder="多个用英文逗号分隔，可留空" />
            </t-form-item>
            <t-form-item v-if="memoryDialog.form.category !== 'person'" label="群 ID">
              <t-input :disabled="memoryDialog.mode === 'edit'" v-model="memoryDialog.form.group_id_list" placeholder="多个用英文逗号分隔，可留空" />
            </t-form-item>
          </t-form>
        </t-dialog>
      </template>

      <template v-else-if="capability === 'contexts'">
        <div v-if="!selectedSenderId" class="context-users">
          <div class="search-form search-form--simple">
            <div class="context-user-search">
              <t-input v-model="usersQuery" placeholder="搜索昵称、用户 ID、群名或群 ID" aria-label="搜索上下文用户" clearable @enter="searchUsers">
                <template #prefix-icon><SearchIcon /></template>
              </t-input>
              <t-tooltip content="刷新用户列表">
                <t-button shape="square" variant="text" aria-label="刷新用户列表" :loading="loadingUsers" @click="refreshUsers">
                  <template #icon><RefreshIcon /></template>
                </t-button>
              </t-tooltip>
            </div>
            <span class="muted">共 {{ usersTotal }} 位用户曾与当前角色对话</span>
          </div>
          <t-table v-if="users.length || loadingUsers" :loading="loadingUsers" row-key="sender_id" :data="users" :columns="userColumns" :hover="true" @row-click="onUserRowClick">
            <template #sender="{ row }"><div>{{ row.sender_name }}</div><div class="mono muted">{{ row.sender_id }}</div></template>
            <template #group="{ row }">{{ row.group_name || '-' }}</template>
            <template #last="{ row }">{{ row.last_time || '-' }}</template>
          </t-table>
          <div v-else-if="!loadingUsers" class="empty-state">{{ usersQuery.trim() ? "没有匹配的会话用户。" : "暂无与当前角色的对话记录。" }}</div>
          <t-pagination v-if="usersTotal" class="pagination" :current="usersPage" :page-size="20" :total="usersTotal" :show-page-size="false" show-jumper @current-change="loadUsers" />
        </div>
        <div v-else class="context-detail">
          <div class="context-detail-head">
            <t-button variant="outline" @click="clearSelection">返回用户列表</t-button>
            <strong>{{ selectedTitle }}</strong>
            <span class="mono muted">{{ selectedSenderId }}</span>
            <t-button variant="outline" @click="turnFinderVisible = true">查找对话</t-button>
          </div>
          <ContextUsagePanel
            :used-tokens="estimatedContextTokens"
            :limit-tokens="contextLimitTokens"
            :started-at="contextStartedAt"
            :last-message-at="lastMessageAt"
            :clearing="clearingContext"
            :busy="hasActiveTurn"
            @clear="clearContext"
          />
          <p v-if="compacted" class="muted">当前推理窗口已压缩；下方展示原始对话，部分旧内容已由摘要替代。</p>
          <p v-if="associationIncomplete" class="muted">旧版上下文的轮次关联不完整，历史归属可能无法完全还原。</p>
          <t-button v-if="historyCursor" variant="outline" :loading="loadingHistory" @click="loadHistory">加载更早的历史消息</t-button>
          <ChatContextFlow
            :service-id="serviceId"
            ref="contextFlowRef"
            :backend="backend"
            :loading-context="loadingContext"
            :turns="turns"
            :archived-turns="archivedTurns"
            :estimated-context-tokens="estimatedContextTokens"
            :input-tokens="inputTokens"
            :output-tokens="outputTokens"
            :average-tokens-per-second="averageTokensPerSecond"
            :average-cache-hit-rate="averageCacheHitRate"
            :selected-sender-id="selectedSenderId"
            :deleting-turn-id="deletingTurnId"
            @delete-turn="deleteTurn"
          />
          <ChatTurnFinder v-model:visible="turnFinderVisible" :service-id="serviceId" :sender-id="selectedSenderId" @select="focusTurn" />
        </div>
      </template>

      <template v-else>
        <div class="search-form search-form--simple"><t-input v-model="image.nameQuery" placeholder="图片名" clearable @enter="searchImages" /><t-input v-model="image.descriptionQuery" placeholder="图片描述" clearable @enter="searchImages" /><t-input-number v-model="image.limit" :min="1" :max="50" /><t-button theme="primary" :loading="image.loading" @click="searchImages">搜索</t-button></div>
        <div v-if="image.items.length" class="image-grid"><article v-for="item in image.items" :key="item.object_id" class="image-item"><img v-if="item.url && !failedPreviews.has(item.object_id)" :src="item.url" :alt="item.name || item.media_id || '图片'" referrerpolicy="no-referrer" loading="lazy" @error="onImageError(item.object_id)" /><div v-else class="image-placeholder">无预览</div><div class="image-info"><strong>{{ item.name || item.media_id || '未命名图片' }}</strong><p>{{ item.description || '未提供图片描述' }}</p><div><t-tag v-for="kind in item.match_kinds" :key="kind" size="small" variant="light" :theme="kind === 'keyword' ? 'primary' : 'default'">{{ matchLabel(kind) }}</t-tag><t-tag v-if="item.score != null" size="small" variant="light" theme="warning">关联度 {{ formatScore(item.score) }}</t-tag></div><span class="muted">{{ item.source || item.backend }}</span></div></article></div>
        <div v-else-if="image.searched && !image.loading" class="empty-state">无匹配图片。</div>
      </template>
    </t-card>
  </section>
</template>

<script setup lang="ts">
const { selectedService } = defineProps<{ selectedService?: string }>();
import { computed } from "vue";
import AdminPageHeader from "../components/AdminPageHeader.vue";
const memoryCategoryOptions = [
  { label: "事实概念", value: "concept" },
  { label: "人物", value: "person" },
  { label: "行为", value: "behavioral" },
];

import { useDataExplorerDetailPage } from "./DataExplorerDetail";
import ChatContextFlow from "./ChatContextFlow.vue";
import ChatTurnFinder from "./ChatTurnFinder.vue";
import ContextUsagePanel from "./ContextUsagePanel.vue";
import { CloseIcon, SearchIcon, RefreshIcon } from "tdesign-icons-vue-next";

const {
  capability,
  service,
  loadingService,
  unavailable,
  message,
  messageColumns,
  searchMessages,
  onMessagePaginationChange,
  memory,
  memoryDialog,
  searchMemories,
  mutateMemory,
  submitMemoryDialog,
  image,
  searchImages,
  failedPreviews,
  onImageError,
  contentSegments,
  onMessageMediaError,
  toggleMessageDetail,
  hasMessageDetail,
  isMessageDetailOpen,
  toggleMessageQuote,
  isMessageQuoteOpen,
  rowQuote,
  quoteTitle,
  quoteMeta,
  quoteSegments,
  previewMessageMedia,
  previewBaseWidth,
  previewScale,
  openMessageMedia,
  closeMessageMedia,
  onPreviewLoad,
  onPreviewWheel,
  pageTitle,
  userColumns,
  onUserRowClick,
  serviceTypeLabel,
  matchLabel,
  formatScore,
  library,
  serviceId,
  backend,
  loadingUsers,
  usersTotal, usersPage, usersQuery, searchUsers, refreshUsers, historyCursor, loadingHistory, loadHistory, compacted, associationIncomplete,
  users,
  selectedSenderId,
  selectedTitle,
  loadingContext,
  clearingContext,
  deletingTurnId,
  turns,
  archivedTurns,
  estimatedContextTokens,
  contextLimitTokens,
  contextStartedAt,
  lastMessageAt,
  hasActiveTurn,
  inputTokens,
  outputTokens,
  averageTokensPerSecond,
  averageCacheHitRate,
  loadUsers,
  clearSelection,
  clearContext,
  deleteTurn,
  turnFinderVisible,
  contextFlowRef,
  focusTurn,
} = useDataExplorerDetailPage(selectedService);

const detailBreadcrumbs = computed(() => [
  { label: "数据检索", to: "/data-explorer" },
  { label: pageTitle.value, to: `/data-explorer/${capability}` },
  { label: library?.value?.name || service.value?.name || "详情" },
]);
</script>

<style scoped lang="scss">
@use "./DataExplorerDetail" as *;
</style>
