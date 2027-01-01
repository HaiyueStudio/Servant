import entries from './catalog.json' with {type:'json'};

function freeze(obj) {
  if (obj && typeof obj === 'object') {
    Object.values(obj).forEach(freeze);
    Object.freeze(obj);
  }
  return obj;
}
export const catalog = freeze(entries);
export const manifest = freeze({
  id: 'haiyue.pet', protocol: 1, kind: 'adapter',
  permissions: ['events.turn','events.approval','events.tool',...catalog.map(t=>t.permission)]
});
export function authorize(request) {
  if (request?.protocol!==1 || request.kind!=='adapter' || request.id!==manifest.id ||
      Object.keys(request).some(k=>!Object.hasOwn(manifest,k)) ||
      !Array.isArray(request.permissions) || request.permissions.some(x=>!manifest.permissions.includes(x)))
    throw Error('Unsupported Pet protocol or permission');
  const granted = new Set(request.permissions);
  if (!granted.has('events.turn') && (granted.has('events.tool') || granted.has('events.approval')))
    throw Error('Turn events required');
  return granted;
}
export function presentation(tool,args) {
  const spec=catalog.find(t=>t.name===tool);
  if (!spec || !args || typeof args!=='object' || Array.isArray(args) ||
      Object.keys(args).length!==spec.input.required.length ||
      spec.input.required.some(k=>!Object.hasOwn(args,k))) throw Error('Invalid Pet tool or arguments');
  if(tool==='pet_say'){
    const text=args.text;
    if(typeof text!=='string'||!text.trim()||[...text].length>72||/[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/u.test(text))
      throw Error('Invalid Pet text');
    return Object.freeze({tool:'say',text});
  }
  if(tool==='pet_point'){
    if(!spec.input.properties.direction.enum.includes(args.direction))throw Error('Invalid Pet direction');
    return Object.freeze({tool:'point',direction:args.direction});
  }
  return Object.freeze({tool:'wave'});
}
