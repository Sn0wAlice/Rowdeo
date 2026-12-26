/** esbuild puts the text of the file in the bundle. */
declare module "*.svg" {
  const svg: string;
  export default svg;
}
