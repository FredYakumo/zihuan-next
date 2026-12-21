<template>
  <div class="charts">
    <section v-if="kind !== 'images'">
      <header>
        <strong>{{ kind === "messages" ? "每日消息量" : kind === "contexts" ? "每日轮次 (UTC)" : "记忆类别分布" }}</strong>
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
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { init, use, type ECharts } from "echarts/core";
import { BarChart, LineChart, PieChart } from "echarts/charts";
import { GridComponent, TooltipComponent, LegendComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import type { LibraryStats } from "../../api/client";

use([BarChart, LineChart, PieChart, GridComponent, TooltipComponent, LegendComponent, CanvasRenderer]);
const props = defineProps<{ rows: { name: string; stats?: LibraryStats }[]; kind: string }>();
const emit = defineEmits<{ filter: [name: string] }>();
const days = ref(7);
const trend = ref<HTMLDivElement>();
const distribution = ref<HTMLDivElement>();
let extra: ECharts | undefined;
let chart: ECharts | undefined;
const observer = new ResizeObserver(() => { extra?.resize(); chart?.resize(); });

function render() {
  const axis = { axisLabel: { color: "#909399" }, splitLine: { lineStyle: { color: "#8882" } } };
  const base = { grid: { top: 18, bottom: 32, left: 52, right: 20 }, tooltip: { trigger: "axis", renderMode: "richText" } };
  chart?.setOption({
    ...base,
    xAxis: { type: "category", data: props.rows.map(row => row.name), ...axis },
    yAxis: { type: "value", minInterval: 1, ...axis },
    series: [{ type: "bar", barMaxWidth: 40, itemStyle: { color: "#5189ed", borderRadius: [5,5,0,0] }, data: props.rows.map(row => row.stats?.total) }],
  });
  if (props.kind === "memories") {
    extra?.setOption({
      tooltip: { renderMode: "richText" },
      legend: { bottom: 0, textStyle: { color: "#909399" } },
      series: [{ type: "pie", radius: ["46%", "72%"], center: ["50%", "44%"], label: { show: false },
        data: ["人物", "概念", "行为"].map((name, index) => ({ name, value: props.rows.reduce((sum, row) => sum + (row.stats?.counts?.[index] ?? 0), 0) })) }],
    });
  } else if (props.kind === "messages" || props.kind === "contexts") {
    const dates = Array.from({ length: days.value }, (_, index) => {
      const date = new Date();
      if (props.kind === "contexts") {
        date.setUTCDate(date.getUTCDate() - days.value + 1 + index);
        return date.toISOString().slice(0, 10);
      }
      date.setDate(date.getDate() - days.value + 1 + index);
      return date.toLocaleDateString("sv-SE");
    });
    extra?.setOption({
      ...base,
      xAxis: { type: "category", data: dates.map(date => date.slice(5)), ...axis },
      yAxis: { type: "value", minInterval: 1, ...axis },
      series: [{ type: "line", areaStyle: { opacity: 0.1 }, data: dates.map(date => props.rows.reduce((sum, row) => sum + (row.stats?.daily?.[date] ?? 0), 0)) }],
    });
  }
}

onMounted(() => {
  chart = init(distribution.value!);
  chart.on("click", event => emit("filter", event.name));
  observer.observe(distribution.value!);
  if (trend.value) {
    extra = init(trend.value);
    observer.observe(trend.value);
  }
  render();
});
watch([days, () => props.rows], render, { deep: true });
onBeforeUnmount(() => { observer.disconnect(); chart?.dispose(); extra?.dispose(); });
</script>

<style scoped lang="scss">
.charts { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 380px), 1fr)); gap: 14px; }
section { min-width: 0; padding: 16px; border: 1px solid var(--admin-border); border-radius: 10px; background: var(--admin-bg-panel); }
header { display: flex; justify-content: space-between; height: 28px; }
select { color: inherit; background: var(--admin-bg-panel); border: 1px solid var(--admin-border); border-radius: 5px; }
.plot { height: 215px; }
</style>
