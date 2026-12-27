/** The same names, with a number after those that come again. */
export function distinctNames(names: string[]): string[] {
  const used = new Set<string>();
  return names.map((name) => {
    let own = name;
    for (let number = 2; used.has(own); number += 1) {
      own = `${name} (${String(number)})`;
    }
    used.add(own);
    return own;
  });
}
