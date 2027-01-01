/** Local three-task preview. This fixture never opens a real project or writes a gap. */
import { readFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { createConnection } from 'node:net';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';

const file = join(process.env.LOCALAPPDATA, 'HaiyuePet', 'listener.json');
if ((await stat(file)).size > 256) throw Error('Unexpected endpoint size');
const { v, pipe } = JSON.parse(await readFile(file,'utf8'));
if (v !== 1 || typeof pipe !== 'string' || !/^\\\\\.\\pipe\\HaiyuePet-v1-[0-9a-f]{32}$/.test(pipe)) throw Error('Invalid Pet endpoint');
const samples = (await readFile(new URL('../tests/fixtures/studio.jsonl',import.meta.url),'utf8')).trim().split(/\r?\n/).map(line => JSON.parse(line));
const client = createConnection(pipe);
await once(client, 'connect');
client.on('error', () => client.destroy());
client.on('data', () => console.log('收到模拟任务定位请求，演示不会打开外部应用。'));
const publish = sample => client.write(JSON.stringify({...sample,project:'pet-demo'})+'\n');
try {
  console.log('仅在小鲸窗口回放 pet-demo。右键小鲸，打开「任务与能力」。');
  publish(samples[1]);
  await delay(10000);
  if (!client.destroyed) {
    console.log('任务 a 完成，重复发送同一次完成通知。');
    for (let i=0;i<3;i++) publish(samples[2]);
    await delay(8000);
  }
  if (!client.destroyed) {
    console.log('任务 b 失败、c 取消。');
    publish(samples[3]);
    await delay(5000);
  }
} finally { client.end(); }
