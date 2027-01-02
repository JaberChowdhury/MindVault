import { useEffect, useState } from 'react';
import { SegmentedControl, SegmentedControlItem } from 'macbetter/segmented-control';
import type { Scheme } from '../../types/site';
export default function ThemeToggle(){
  const [scheme,setScheme]=useState<Scheme>('light');
  useEffect(()=>{const s=(document.documentElement.dataset.scheme as Scheme)||(matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light');setScheme(s);},[]);
  const apply=(v:string|null)=>{if(!v)return;const s=v as Scheme;setScheme(s);document.documentElement.dataset.scheme=s;try{localStorage.setItem('mv-scheme',s)}catch{}};
  return <SegmentedControl size="sm" value={scheme} onValueChange={apply} aria-label="Color scheme"><SegmentedControlItem value="light">Light</SegmentedControlItem><SegmentedControlItem value="dark">Dark</SegmentedControlItem></SegmentedControl>;
}
