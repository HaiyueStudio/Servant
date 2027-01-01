import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

export function hooksFor(executable) {
  // Only literal installation paths, never prompt text, in a command.
  const path=resolve(executable);
  if (!/^[A-Za-z]:\\[\p{L}\p{N} ._()\\-]+$/u.test(path)) throw new Error('Unsupported Windows installation path');
  const command=(/^[A-Za-z]:[\\\w.-]+$/.test(path)?path.replaceAll('\\','/'):'"'+path+'"')+' --codex-hook';
  const events=['UserPromptSubmit','PermissionRequest','PreToolUse','PostToolUse','Stop','Interrupt'];
  return {hooks:Object.fromEntries(events.map(event=>[event,[{hooks:[{type:'command',command,timeout:2}]}]]))};
}
if (process.argv[1] && import.meta.url===pathToFileURL(resolve(process.argv[1])).href)
  console.log(JSON.stringify(hooksFor(process.argv[2]??'dist/HaiyuePet.exe'),null,2));
