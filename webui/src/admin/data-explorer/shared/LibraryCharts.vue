<template>
  <div class="charts">
    <section v-if="kind !== 'images'">
      <header>
        <strong>{{
          kind === "messages" ? "每日消息量" : kind === "contexts" ? "每日轮次 (UTC)" : "记忆类别分布"
        }}</strong>
        <select v-if="kind !== 'memories'" v-model="days" aria-label="统计周期">
          <option v-for="period in [7, 30, 90]" :key="period" :value="period">近 {{ period }} 天</option>
        </select>
      </header>
      <div ref="trend" class="plot" />
    </section>
    <section>
      <header><strong>{{ kind === "contexts" ? "各 Service 会话数" : "各库数据量" }}</strong></header>
      <div ref="distribution" class="plot" />
    </section>
  </div>
</template>

<script setup lang="ts">
import {
  useLibraryCharts,
  type LibraryChartsEmit,
  type LibraryChartsProps,
} from "./LibraryCharts";

const props = defineProps<LibraryChartsProps>();
const emit = defineEmits<LibraryChartsEmit>();
const { days, trend, distribution } = useLibraryCharts(props, emit);
</script>

<style scoped lang="scss">
@use "./LibraryCharts" as *;
</style>
