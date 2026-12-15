import {initializeTestEnvironment, assertFails, assertSucceeds} from '@firebase/rules-unit-testing';
import {doc, getDoc, setDoc, writeBatch, serverTimestamp, getDocs, collection} from 'firebase/firestore';
import {readFileSync} from 'node:fs';
if (!process.env.FIRESTORE_EMULATOR_HOST) throw Error('Run with the Firestore emulator');
const env = await initializeTestEnvironment({projectId:'demo-activity-hq',firestore:{rules:readFileSync('firestore.rules','utf8')}});
try {
 const db=env.authenticatedContext('alice').firestore();
 const other=env.authenticatedContext('bob').firestore();
 const admin=env.authenticatedContext('zrQLT0w3qQTRJ2vDdhv9yrg6STE3').firestore();
 const day='users/alice/days/2026-12-15';
 const p=doc(db,'users/alice/settings/privacy'), r=doc(db,'sharedReports/alice');
 const record={tasks:Array(7).fill(true),notes:'test'};
 const report={username:'Alice',consent:true,daily:100,weekly:50.5,monthly:-1,updatedAt:serverTimestamp()};
 await assertSucceeds(setDoc(doc(db,day),record));
 for(const client of [other,admin,env.unauthenticatedContext().firestore()]){
  await assertFails(getDoc(doc(client,day)));
  await assertFails(setDoc(doc(client,day),record));
 }
 for(const bad of [{tasks:[true]},{tasks:Array(7).fill(1)},{notes:'a'.repeat(100001)},{extra:true}]){
  await assertFails(setDoc(doc(db,day),{...record,...bad}));
 }
 await assertFails(setDoc(r,report));
 const opt=writeBatch(db);
 opt.set(p,{choice:'share',version:1});
 opt.set(r,report);
 await assertSucceeds(opt.commit());
 await assertSucceeds(getDocs(collection(admin,'sharedReports')));
 await assertFails(getDocs(collection(other,'sharedReports')));
 await assertFails(getDoc(doc(other,'sharedReports/alice')));
 for(const bad of [{daily:101},{monthly:-2},{notes:'private'},{consent:false},{updatedAt:new Date(0)}]){
  await assertFails(setDoc(r,{...report,...bad}));
 }
 await assertFails(setDoc(p,{choice:'private',version:1}));
 const withdraw=writeBatch(db);
 withdraw.set(p,{choice:'private',version:1});
 withdraw.delete(r);
 await assertSucceeds(withdraw.commit());
 await assertFails(setDoc(r,report));
 console.log('Firestore security checks passed');
} finally { await env.cleanup(); }
