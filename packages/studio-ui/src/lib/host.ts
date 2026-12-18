import type { BuildersHost } from '@kelir/builders'
import type { LookupOption, Page } from '@kelir/builders/types'

/**
 * What the builders and the preview ask of their host. A lookup field shows
 * sample options: the preview asks no Kelir, so it works offline and never
 * shows a tenant's records (Studio UI §6.3).
 */
export const studioHost: BuildersHost = {
  async listLookupOptions(source, query): Promise<Page<LookupOption>> {
    const all = [1, 2, 3].map((n) => ({
      value: `sample-${n}`,
      label: `Sample ${n} (${source})`,
      description: `SAMPLE-${n}`,
    }))
    const search = query.search?.toLowerCase() ?? ''
    const items = all.filter((o) => o.label.toLowerCase().includes(search))
    return { items, meta: { page: 1, pageSize: items.length, total: items.length } }
  },
}
