declare module "*.css";

declare module "*.png" {
  const url: string;
  export default url;
}

declare module "*.ico" {
  const url: string;
  export default url;
}
