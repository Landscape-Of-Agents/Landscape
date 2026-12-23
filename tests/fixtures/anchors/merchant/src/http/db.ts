export const db = {
  async query(text: string, values: unknown[]): Promise<any[]> {
    return [{ text, values }];
  },
};
