{-# LANGUAGE OverloadedStrings,ScopedTypeVariables #-}
module Main where
import FujiAF.Host
import Emulation.NativeCase
import qualified Emulation.NativeObservation as N
import qualified Emulation.OwnedCase as O
import Control.Exception (SomeException, evaluate, try)
import Control.Monad
import Data.Aeson(Value(..))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import qualified Data.ByteString.Lazy as BL
import Data.Bits
import Data.IORef
import qualified Data.Map.Strict as M
import Data.Word
import Data.Char(toLower)
import Numeric(showHex)
import FujiAF.JSON(encodeCanonical)
import Data.List
import Data.Maybe(fromMaybe)
import System.Directory
import System.Environment
import System.Exit
import System.FilePath
import System.Posix.Files

modifyAt :: String -> Int -> (Value -> Value) -> Value -> Value
modifyAt key index change c=set key (arr[if i==index then change v else v|(i,v)<-zip[0::Int ..](list(get c key))])c
remove :: String -> Value -> Value
remove key(Object x)=Object(KM.delete(K.fromString key)x)
remove _ x=x
data DispatchForm = PcTable | RegisterTable deriving (Eq,Show)
data DispatchControl = DeclaredTarget | InteriorTarget | LocalTarget | ConditionFalse | ThumbTarget | UnalignedTarget | UnknownTarget | ShortFunction | UnreadableTable | OverflowTable deriving (Eq,Show)

dispatchRegressions :: FilePath -> IO ()
dispatchRegressions runner=withTemporary "fuji-dispatch-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     fn address size=obj[("address",hex address),("size",n size)]
     region name address size permissions initial=obj[("id",s name),("address",hex address),("size",n size),("permissions",s permissions),("initial",initial)]
     controls=[DeclaredTarget,InteriorTarget,LocalTarget,ConditionFalse,ThumbTarget,UnalignedTarget,UnknownTarget,ShortFunction,UnreadableTable,OverflowTable]
 -- A PC-relative index shift wraps modulo 2^32 inside the table, so only the register base overflows.
 forM_[(form,control)|form<-[PcTable,RegisterTable],control<-controls,(form,control)/=(PcTable,OverflowTable)]$ \(form,control)->do
  let name=map toLower(show form++"-"++show control)
      target=case control of
       InteriorTarget->0x1044
       LocalTarget->0x1024
       ThumbTarget->0x1041
       UnalignedTarget->0x1042
       UnknownTarget->0x1048
       ShortFunction->0x1044
       _->0x1040
      instruction=case form of PcTable->0x979ff100;RegisterTable->0x9792f103
      words'=[0xe1a0400e,0xeb000004,0xe2800002,0xe1a0e004,0xe12fff1e,0,0, instruction,0xe12fff1e,target,0,0,0,0,0,0xe3a00007,0xe12fff1e,0xe12fff1e]::[Word32]
      bytes=B.pack[fromIntegral(word `shiftR` offset)|word<-words',offset<-[0,8,16,24]]
      artifactName=name<.>"bin"
      tableBase=if control `elem` [UnreadableTable,ConditionFalse] then 0x2000 else if control==OverflowTable then 0xfffffffc else 0x1028
      index=if control==OverflowTable || control==ConditionFalse then (case form of PcTable->0x40000000;RegisterTable->1) else if control==UnreadableTable && form==PcTable then 0x400 else 0
      status=case control of
       ThumbTarget->"unsupported_instruction"
       UnalignedTarget->"unsupported_instruction"
       UnknownTarget->"unknown_call"
       ShortFunction->"unknown_call"
       UnreadableTable->"memory_guard"
       OverflowTable->"memory_guard"
       _->"returned"
      returned=status=="returned"
      result=if control==DeclaredTarget then 9 else if control==ConditionFalse && form==PcTable then 0x40000002 else 2
  B.writeFile(root </> artifactName)bytes
  hash<-sha256 bytes
  let art=obj[("id",s "dispatch"),("path",s artifactName),("size",n(fromIntegral(B.length bytes))),("sha256",s hash)]
      registers=merge(get base "registers")[("r0",hex(if form==PcTable then index else 0)),("r2",hex tableBase),("r3",hex index),("cpsr",hex(if control==ConditionFalse then 0x20000010 else 0x10))]
      fixture=merge base[("id",s name),("provenance",s "NativeTests.hs: hand-encoded A32 dispatch, caller adds two after preserved-frame return"),("artifacts",arr[art]),("registers",registers),("regions",arr[region "code" 0x1004(fromIntegral(B.length bytes))"rx"(obj[("artifact",s "dispatch"),("offset",n 0),("length",n(fromIntegral(B.length bytes)))]),region "exit" 0x1080 4 "rx"(obj[("zero",b True)]),region "stack" 0x3000 32 "rw"(obj[("zero",b True)])]),("functions",arr[fn 0x1004 20,fn 0x1020 8,fn 0x1040(if control==ShortFunction then 4 else 8)]),("expected",obj[("status",s status),("registers",if returned then obj[("r0",hex result),("lr",hex 0x1080),("pc",hex 0x1080)] else obj[("r4",hex 0x1080)]),("memory",arr[]),("events",arr[])])]
      path=root </> name<.>"json"
  B.writeFile path(encodeCanonical fixture)
  (code,report)<-runCase runner path
  ensure(code==0 && get report "status"==s "passed")(name++": "++show report)
-- A case declaring functionCount functions runs; one more is an invalid case.
functionLimitRegressions :: FilePath -> IO ()
functionLimitRegressions runner=withTemporary "fuji-function-limit-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 copyFile "emulation/fixtures/arithmetic.bin"(root </> "arithmetic.bin")
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     declared=list(get base "functions")
     paddingBase=0x10000
     padding=obj[("id",s "padding"),("address",hex paddingBase),("size",n(fromIntegral(4*functionCount))),("permissions",s "rx"),("initial",obj[("zero",b True)])]
     fixture count=merge base[("regions",arr(list(get base "regions")++[padding])),("functions",arr(declared++[obj[("address",hex(paddingBase+4*fromIntegral i)),("size",n 4)]|i<-[0..count-1]]))]
     path=root </> "function-limit.json"
 forM_[(functionCount-length declared,0,"passed"),(functionCount-length declared+1,1,"invalid_case")]$ \(count,expected,status)->do
  B.writeFile path(encodeCanonical(fixture count))
  (code,report)<-runCase runner path
  ensure(code==expected && get report "status"==s status)("function limit with "++show(count+length declared)++" functions: "++show report)

instructionLimitRegressions :: FilePath -> FilePath -> IO ()
instructionLimitRegressions runner checker=withTemporary "fuji-instruction-limit-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 copyFile "emulation/fixtures/arithmetic.bin"(root </> "arithmetic.bin")
 let path=root </> "instruction-limit.json"
 forM_[(DefaultMemory,4000000,True),(DefaultMemory,4000001,False)
      ,(Resource8,4000001,True),(Resource8,16000000,True),(Resource8,16000001,False)]$ \(profile,budget,accepted)->do
  let fixture=set "limits"(obj[("instructions",n budget),("wall_ms",n finishingWallMs)])base
      profiled=case profile of DefaultMemory->fixture;Resource8->set "memory_profile"(s "resource8")fixture
  B.writeFile path(encodeCanonical profiled)
  (timed,schemaCode,_,_)<-runBounded 15000000(1024*1024)checker["--schemafile","schemas/native-case.schema.json",path]B.empty
  ensure(not timed && schemaCode==(if accepted then ExitSuccess else ExitFailure 1))("instruction schema boundary "++show(profile,budget))
  (code,report)<-runCase runner path
  ensure(code==(if accepted then 0 else 1) && get report "status"==s(if accepted then "passed" else "invalid_case"))("instruction limit "++show(profile,budget)++": "++show report)
 (_,countdownPath)<-isolationCase root "resource-countdown"[0xe2500001,0x1afffffd,0xe12fff1e]
  [("r0",2100000)](16000000,finishingWallMs)(expectation "returned"[("r0",0),("cpsr",0x60000010),("pc",0xa000)][])
 countdown<-B.readFile(root</>countdownPath)>>=jsonRead
 B.writeFile path(encodeCanonical(set "memory_profile"(s "resource8")countdown))
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed" && num(get(get report "runner")"instructions")==4200001)("resource execution beyond default instructions: "++show report)
-- Each public contract limit admits a case at the limit and refuses one past it.
-- The size, total and JSON boundaries are adapter admissions; the counts that
-- stay small also run to a passing result through the engine.
contractLimitRegressions :: FilePath -> IO ()
contractLimitRegressions runner=withTemporary "fuji-contract-limit-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 copyFile "emulation/fixtures/arithmetic.bin"(root </> "arithmetic.bin")
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     pad name address size=obj[("id",s name),("address",hex address),("size",n size),("permissions",s "rw"),("initial",obj[("zero",b True)])]
     art name file size digest=obj[("id",s name),("path",s file),("size",n size),("sha256",s digest)]
     baseBytes=sum[num(get r "size")|r<-list(get base "regions")]
     path=root </> "case.json"
     write item=B.writeFile path(encodeCanonical item)
     admits=do
       result<-try(loadCase path)
       case result of
        Left (_::SomeException)->pure False
        Right _->pure True
     boundary label at past=do
       write at
       yes<-admits
       ensure yes(label++" at the limit was refused")
       write past
       no<-admits
       ensure(not no)(label++" past the limit was admitted")
     running label at past=do
       write at
       (code,report)<-runCase runner path
       ensure(code==0 && get report "status"==s "passed")(label++" at the limit: "++show report)
       write past
       no<-admits
       ensure(not no)(label++" past the limit was admitted")
 big<-sha256(B.replicate sizeBytes 0x5a)
 bigPlus<-sha256(B.replicate (sizeBytes+1) 0x5a)
 B.writeFile(root </> "big.bin")(B.replicate sizeBytes 0x5a)
 B.writeFile(root </> "big-plus.bin")(B.replicate (sizeBytes+1) 0x5a)
 let artsOf xs=arr(list(get base "artifacts")++xs)
 running "artifact size"
   (merge base[("artifacts",artsOf[art "big" "big.bin" (toInteger sizeBytes) big])])
   (merge base[("artifacts",artsOf[art "big" "big-plus.bin" (toInteger(sizeBytes+1)) bigPlus])])
 let one=toInteger sizeBytes
     two=toInteger totalBytes-baseBytes-one
     total extra=merge base[("regions",arr(list(get base "regions")++extra))]
 boundary "total mapped bytes"
   (total[pad "pad-a" 0x00100000 one,pad "pad-b" 0x00300000 two])
   (total[pad "pad-a" 0x00100000 one,pad "pad-b" 0x00300000 (two+4)])
 extras<-forM [length(list(get base "artifacts")) .. artifactCount-1]$ \i->do
   let name="pad"++show i<.>"bin"
       bytes=B.pack[fromIntegral i]
   B.writeFile(root </> name)bytes
   digest<-sha256 bytes
   pure(art ("pad"++show i) name 1 digest)
 let moreBytes=B.pack[0xff::Word8]
 B.writeFile(root </> "one-more.bin")moreBytes
 more<-sha256 moreBytes
 running "artifact count"
   (merge base[("artifacts",arr(list(get base "artifacts")++extras))])
   (merge base[("artifacts",arr(list(get base "artifacts")++extras++[art "one-more" "one-more.bin" 1 more]))])
 let event i=obj[("address",hex(fromIntegral(0x5000+4*i))),("inputs",obj[]),("outputs",obj[("r0",hex 0)])]
     expecting count=merge base[("expected",set "events"(arr(map event [0::Int .. count-1]))(get base "expected"))]
 boundary "expected events" (expecting eventCount) (expecting(eventCount+1))
 let stub i=obj[("address",hex(fromIntegral(0x6000+4*i))),("inputs",obj[]),("outputs",obj[("r0",hex 0)]),("side_effects",s "registers-only")]
     declaring count=merge base[("stubs",arr(map stub [0::Int .. count-1]))]
 running "declared stubs" (declaring stubCount) (declaring(stubCount+1))
 let stripped=set "provenance"(s "")base
     fixed=B.length(encodeCanonical stripped)
     provenance bytes=set "provenance"(s(replicate bytes 'x'))stripped
 boundary "case JSON bytes" (provenance(caseBytes-fixed)) (provenance(caseBytes-fixed+1))

regionCountRegressions :: FilePath -> FilePath -> IO ()
regionCountRegressions runner checker=withTemporary "fuji-region-count-tests"$ \root->do
 let codeWords=[0xe5921000,0xe2811001,0xe5821000,0xe12fff1e]::[Word32]
     storeWords=[0xe5820000,0xe12fff1e]::[Word32]
     code=wordBytes codeWords
     storeCode=wordBytes storeWords
 B.writeFile(root</>"region-count.bin")code
 B.writeFile(root</>"region-count-store.bin")storeCode
 codeDigest<-sha256 code
 storeDigest<-sha256 storeCode
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     zero=obj[("zero",b True)]
     region name address size permissions initial=obj[("id",s name),("address",hex address),("size",n size),("permissions",s permissions),("initial",initial)]
     lastAddress=0xc000+4*124::Word32
     dataRegion stride i size permissions=region("data"++show i)(0xc000+stride*fromIntegral i)(fromIntegral size)permissions zero
     artifact ident path bytes digest'=obj[("id",s ident),("path",s path),("size",n(fromIntegral(B.length bytes))),("sha256",s digest')]
     baseRegions artifactId codeLength=[region "code" 0x8000 codeLength "rx"(obj[("artifact",s artifactId),("offset",n 0),("length",n codeLength)]),region "exit" 0xa000 4 "rx" zero,region "stack" 0xb000 32 "rw" zero]
     fixture ident artifactValue codeLength registers regions expectedStatus expectedRegisters expectedMemory=obj
      [("schema_version",n 1),("id",s ident),("origin",s "synthetic")
      ,("provenance",s "NativeTests.hs: high region-count boundary")
      ,("cpu",obj[("architecture",s "arm"),("model",s "cortex-r5f"),("mode",s "arm"),("endian",s "little")])
      ,("artifacts",arr[artifactValue])
      ,("entry",hex 0x8000),("exit",hex 0xa000),("registers",registers)
      ,("regions",arr regions)
      ,("functions",arr[obj[("address",hex 0x8000),("size",n codeLength)]])
      ,("stubs",arr[])
      ,("limits",obj[("instructions",n 1000),("wall_ms",n 10000)])
      ,("expected",obj[("status",s expectedStatus),("registers",obj expectedRegisters),("memory",arr expectedMemory),("events",arr[])])
      ,("exclusions",arr[s "high region count control"])]
     registers=obj([("r"++show i,hex 0)|i<-[0..12::Int]]++[("r2",hex lastAddress),("sp",hex 0xb010),("lr",hex 0xa000),("cpsr",hex 0x10)])
     storeRegisters=obj([("r"++show i,hex 0)|i<-[0..12::Int],i/=0,i/=2]++[("r0",hex 0xdeadbeef),("r2",hex lastAddress),("sp",hex 0xb010),("lr",hex 0xa000),("cpsr",hex 0x10)])
     codeSize=fromIntegral(B.length code)::Integer
     codeArtifact=artifact "code" "region-count.bin" code codeDigest
     storeArtifact=artifact "store" "region-count-store.bin" storeCode storeDigest
     valid=fixture "region-count" codeArtifact codeSize registers(baseRegions "code" codeSize++[dataRegion 4 i 4 "rw"|i<-[0..124::Int]]) "returned" [("r1",hex 1),("pc",hex 0xa000)][obj[("region",s "data124"),("offset",n 0),("hex",s "01000000")]]
     tooMany=fixture "region-count-129" codeArtifact codeSize registers(baseRegions "code" codeSize++[dataRegion 4 i 4 "rw"|i<-[0..125::Int]]) "returned" [("r1",hex 1)][]
     oversized=fixture "region-count-bytes" codeArtifact codeSize registers(baseRegions "code" codeSize++[dataRegion 0x20000 i 33555 "rw"|i<-[0..124::Int]]) "returned" [("r1",hex 1)][]
     readOnly=fixture "region-count-read-only" storeArtifact 8 storeRegisters(baseRegions "store" 8++[dataRegion 4 i 4 (if i==124 then "r" else "rw")|i<-[0..124::Int]]) "memory_guard" [("r0",hex 0xdeadbeef),("r2",hex lastAddress)][]
     badPermission=fixture "region-count-permission" codeArtifact codeSize registers(baseRegions "code" codeSize++[dataRegion 4 i 4 (if i==124 then "rwx" else "rw")|i<-[0..124::Int]]) "returned" [("r1",hex 1)][]
     path=root</>"region-count.json"
     run label item=do
      B.writeFile path(encodeCanonical item)
      (code',report)<-runCase runner path
      pure(code',report)
     passed label item=do
      (code',report)<-run label item
      ensure(code'==0 && get report "status"==s "passed")(label++": "++show report)
     refused label item=do
      (code',report)<-run label item
      ensure(code'==1 && get report "status"==s "invalid_case")(label++": "++show report)
 passed "128 regions read and write the last region" valid
 (_,_,wire,_)<-loadCase path
 let wireLines=BC.lines wire
     extraRegion=BC.pack "c1f4 4 3 00000000"
     tooManyWire=BC.unlines
       ([if index==4 then BC.pack "129 1 0" else line|(index,line)<-zip[0::Int ..](init wireLines)]++[extraRegion,last wireLines])
 forM_[(wire,ExitSuccess,"returned"),(tooManyWire,ExitFailure 1,"invalid_case")]$ \(input,expectedExit,status)->do
   (timed,code',out,_)<-runBounded 15000000 (8*1024*1024) runner [] input
   result<-jsonRead out
   ensure(not timed && code'==expectedExit && get result "status"==s status)("independent region-count boundary: "++show result)
 forM_[(valid,ExitSuccess),(tooMany,ExitFailure 1)]$ \(item,expectedExit)->do
   B.writeFile path(encodeCanonical item)
   (timed,code',_,_)<-runBounded 15000000 (1024*1024) checker ["--schemafile","schemas/native-case.schema.json",path] B.empty
   ensure(not timed && code'==expectedExit)"region-count schema boundary differs"
 refused "129 regions" tooMany
 refused "128 regions over the mapped-byte budget" oversized
 passed "128 regions refuse a read-only store" readOnly
 refused "128 regions with an unsupported permission" badPermission

-- A read-only region admits an expected byte that equals its initial value, refuses an
-- expected change, and stops a store as memory_guard.
readOnlyRegressions :: FilePath -> IO ()
readOnlyRegressions runner=withTemporary "fuji-read-only-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 copyFile "emulation/fixtures/arithmetic.bin"(root </> "arithmetic.bin")
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     roRegion=obj[("id",s "ro"),("address",hex 0x7000),("size",n 4),("permissions",s "r"),("initial",obj[("zero",b True)])]
     withRo=merge base[("regions",arr(list(get base "regions")++[roRegion]))]
     observed value=merge withRo[("expected",set "memory"(arr(list(get(get withRo "expected")"memory")++[obj[("region",s "ro"),("offset",n 0),("hex",s value)]]))(get withRo "expected"))]
     path=root </> "read-only.json"
 forM_[(observed "00000000",0,"passed"),(observed "01000000",1,"invalid_case")]$ \(fixture,expected,status)->do
  B.writeFile path(encodeCanonical fixture)
  (code,report)<-runCase runner path
  ensure(code==expected && get report "status"==s status)("read-only expectation "++status++": "++show report)
 let words'=[0xe3a00001,0xe5810000,0xe12fff1e]::[Word32]
     bytes=B.pack[fromIntegral(word `shiftR` offset)|word<-words',offset<-[0,8,16,24]]
 B.writeFile(root </> "write-ro.bin")bytes
 digest<-sha256 bytes
 let codeSize=fromIntegral(B.length bytes)::Integer
     artifact=obj[("id",s "write-ro"),("path",s "write-ro.bin"),("size",n codeSize),("sha256",s digest)]
     codeRegion=obj[("id",s "code"),("address",hex 0x8000),("size",n codeSize),("permissions",s "rx"),("initial",obj[("artifact",s "write-ro"),("offset",n 0),("length",n codeSize)])]
     roWriteRegion=obj[("id",s "ro"),("address",hex 0x9000),("size",n 4),("permissions",s "r"),("initial",obj[("zero",b True)])]
     exitRegion=obj[("id",s "exit"),("address",hex 0xa000),("size",n 4),("permissions",s "rx"),("initial",obj[("zero",b True)])]
     stackRegion=obj[("id",s "stack"),("address",hex 0xb000),("size",n 32),("permissions",s "rw"),("initial",obj[("zero",b True)])]
     registers=merge(obj([("r"++show i,hex 0)|i<-[0 .. 12 :: Int]]++[("sp",hex 0xb010),("lr",hex 0xa000),("cpsr",hex 0x10)]))[("r1",hex 0x9000)]
     fixture=obj
       [("schema_version",n 1),("id",s "read-only-write"),("origin",s "synthetic")
       ,("provenance",s "NativeTests.hs: store r0 into a read-only region")
       ,("cpu",get base "cpu"),("artifacts",arr[artifact])
       ,("entry",hex 0x8000),("exit",hex 0xa000),("registers",registers)
       ,("regions",arr[codeRegion,roWriteRegion,exitRegion,stackRegion])
       ,("functions",arr[obj[("address",hex 0x8000),("size",n codeSize)]])
       ,("stubs",arr[])
       ,("limits",obj[("instructions",n 1000),("wall_ms",n finishingWallMs)])
       ,("expected",obj[("status",s "memory_guard"),("registers",obj[("r0",hex 1)]),("memory",arr[]),("events",arr[])])
       ,("exclusions",arr[s "read-only write guard"])]
 B.writeFile path(encodeCanonical fixture)
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed" && get(get report "runner")"status"==s "memory_guard")("store to a read-only region: "++show report)

-- A schema-2 region with an uncached alias: a store through the alias is read through the plain
-- view and reported at the region's base; declarations outside the alias contract are refused.
aliasRegressions :: FilePath -> FilePath -> IO ()
aliasRegressions runner checker=withTemporary "fuji-alias-tests"$ \root->do
 let words'=[0xe5810000,0xe5923000,0xe12fff1e]::[Word32]
     bytes=B.pack[fromIntegral(word `shiftR` offset)|word<-words',offset<-[0,8,16,24]]
 B.writeFile(root</>"alias.bin")bytes
 digest<-sha256 bytes
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     codeSize=fromIntegral(B.length bytes)::Integer
     zero=obj[("zero",b True)]
     region name address size permissions=obj[("id",s name),("address",hex address),("size",n size),("permissions",s permissions),("initial",zero)]
     shared=set "uncached_alias"(b True)(region "shared" 0xc000 0x1000 "rw")
     codeRegion=obj[("id",s "code"),("address",hex 0x8000),("size",n codeSize),("permissions",s "rx"),("initial",obj[("artifact",s "alias"),("offset",n 0),("length",n codeSize)])]
     registers=obj([("r"++show i,hex 0)|i<-[0..12::Int],i`notElem`[0,1,2]]++[("r0",hex 0xcafef00d),("r1",hex 0x4000c1b4),("r2",hex 0xc1b4),("sp",hex 0xb010),("lr",hex 0xa000),("cpsr",hex 0x10)])
     fixture regions=obj
       [("schema_version",n 2),("id",s "uncached-alias"),("origin",s "synthetic")
       ,("provenance",s "NativeTests.hs: store through the uncached alias, load through the plain view")
       ,("cpu",obj[("architecture",s "arm"),("model",s "cortex-r5f"),("mode",s "arm"),("endian",s "little")])
       ,("artifacts",arr[obj[("id",s "alias"),("path",s "alias.bin"),("size",n codeSize),("sha256",s digest)]])
       ,("entry",hex 0x8000),("exit",hex 0xa000),("registers",registers)
       ,("regions",arr([codeRegion,region "exit" 0xa000 4 "rx",region "stack" 0xb000 32 "rw"]++regions))
       ,("functions",arr[obj[("address",hex 0x8000),("size",n codeSize)]])
       ,("stubs",arr[])
       ,("limits",obj[("instructions",n 1000),("wall_ms",n finishingWallMs)])
       ,("expected",obj[("status",s "returned"),("registers",obj[("r3",hex 0xcafef00d),("pc",hex 0xa000)]),("memory",arr[obj[("region",s "shared"),("offset",n 0x1b4),("hex",s "0df0feca")]]),("events",arr[])])
       ,("exclusions",arr[s "uncached alias control"])]
     valid=fixture[shared]
     path=root</>"alias.json"
     schemaAccepts item wanted=do
      B.writeFile path(encodeCanonical item)
      (timed,code,_,_)<-runBounded 15000000(1024*1024)checker["--schemafile","schemas/native-case.schema.json",path]B.empty
      ensure(not timed && code==(if wanted then ExitSuccess else ExitFailure 1))"uncached alias schema admission differs"
     refused label item=do
      B.writeFile path(encodeCanonical item)
      (code,report)<-runCase runner path
      ensure(code==1 && get report "status"==s "invalid_case")("uncached alias "++label++": "++show report)
 schemaAccepts valid True
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed")("uncached alias store and load: "++show report)
 (_,_,wire,_)<-loadCase path
 ensure(BC.pack "c000 1000 3 u 00" `B.isInfixOf` wire)"uncached alias wire marker missing"
 schemaAccepts(set "schema_version"(n 1)valid)False
 refused "in schema version 1"(set "schema_version"(n 1)valid)
 refused "declared false"(fixture[set "uncached_alias"(b False)shared])
 refused "off a page boundary"(fixture[set "address"(hex 0xc010)shared])
 refused "of a partial page"(fixture[set "size"(n 0x800)shared])
 refused "crossing 0x40000000"(fixture[set "uncached_alias"(b True)(region "shared" 0x3ffff000 0x2000 "rw")])
 refused "under another region"(fixture[shared,region "other" 0x4000c100 4 "r"])
 refused "of an executable region past 0x7ffffffc"(fixture[shared,set "uncached_alias"(b True)(region "high" 0x3ffff000 0x1000 "rx")])


-- A schema-2 case may ask for complete per-region access bitmaps. The loader
-- writes the wire marker and region ids, the runner reports one row per region,
-- and the observation parser exposes the same rows. A case without the flag
-- reports none, and schema version 1 or a false flag is refused.
coverageRegressions :: FilePath -> FilePath -> IO ()
coverageRegressions runner checker=withTemporary "fuji-coverage-tests"$ \root->do
 let words'=[0xe5910000,0xe5923000,0xe5813000,0xe12fff1e]::[Word32]
     bytes=B.pack[fromIntegral(word `shiftR` offset)|word<-words',offset<-[0,8,16,24]]
 B.writeFile(root</>"coverage.bin")bytes
 digest<-sha256 bytes
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     codeSize=fromIntegral(B.length bytes)::Integer
     zero=obj[("zero",b True)]
     region name address size permissions=obj[("id",s name),("address",hex address),("size",n size),("permissions",s permissions),("initial",zero)]
     shared=set "uncached_alias"(b True)(region "shared" 0x4000 0x1000 "rw")
     codeRegion=obj[("id",s "code"),("address",hex 0x8000),("size",n codeSize),("permissions",s "rx"),("initial",obj[("artifact",s "coverage"),("offset",n 0),("length",n codeSize)])]
     registers=obj([("r"++show i,hex 0)|i<-[0..12::Int],i`notElem`[1,2]]++[("r1",hex 0x4000),("r2",hex 0x40004004),("sp",hex 0xb010),("lr",hex 0xa000),("cpsr",hex 0x10)])
     fixture coverage=obj(
       [("schema_version",n 2),("id",s "access-coverage"),("origin",s "synthetic")
       ,("provenance",s "NativeTests.hs: read and write one region through its plain and uncached alias views")
       ,("cpu",obj[("architecture",s "arm"),("model",s "cortex-r5f"),("mode",s "arm"),("endian",s "little")])
       ,("artifacts",arr[obj[("id",s "coverage"),("path",s "coverage.bin"),("size",n codeSize),("sha256",s digest)]])
       ,("entry",hex 0x8000),("exit",hex 0xa000),("registers",registers)
       ,("regions",arr[codeRegion,shared,region "exit" 0xa000 4 "rx",region "stack" 0xb000 32 "rw"])
       ,("functions",arr[obj[("address",hex 0x8000),("size",n codeSize)]])
       ,("stubs",arr[])
       ,("limits",obj[("instructions",n 1000),("wall_ms",n finishingWallMs)])
       ,("expected",obj[("status",s "returned"),("registers",obj[("pc",hex 0xa000)]),("memory",arr[]),("events",arr[])])
       ,("exclusions",arr[s "access coverage control"])]
       ++[("access_coverage",b True)|coverage])
     bitmap size spans=B.pack[foldl' (\value bit->if hit(8*byte+bit)then value .|. (1 `shiftL` bit)else value)0[0..7]|byte<-[0..fromIntegral((size+7)`div`8)-1]]
      where hit index=any(\(start,len)->start<=fromIntegral index && fromIntegral index<start+len)spans
     covered=fixture True
     plain=fixture False
     path=root</>"coverage.json"
     schemaAccepts item wanted=do
      B.writeFile path(encodeCanonical item)
      (timed,code,_,_)<-runBounded 15000000(1024*1024)checker["--schemafile","schemas/native-case.schema.json",path]B.empty
      ensure(not timed && code==(if wanted then ExitSuccess else ExitFailure 1))"access-coverage schema admission differs"
     refused label item=do
      B.writeFile path(encodeCanonical item)
      (code,report)<-runCase runner path
      ensure(code==1 && get report "status"==s "invalid_case")(label++": "++show report)
 schemaAccepts covered True
 schemaAccepts(set "schema_version"(n 1)covered)False
 schemaAccepts(set "access_coverage"(b False)covered)False
 B.writeFile path(encodeCanonical covered)
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed")("access coverage case: "++show report)
 (_,regions,wire,_)<-loadCase path
 ensure(BC.pack "FUJI_NATIVE_V1 a" `B.isPrefixOf` wire)"access-coverage wire marker missing"
 ensure(BC.pack "4000 1000 3 shared u 00" `B.isInfixOf` wire)"access-coverage region id missing"
 let rows=get(get report "runner")"coverage"
     row ident=head[r|r<-list rows,get r "id"==s ident]
 ensure(length(list rows)==length regions)"one coverage row per region"
 ensure(get(row "shared")"read"==s(hexBytes(bitmap 0x1000[(0,8)])))"shared read bitmap differs"
 ensure(get(row "shared")"written"==s(hexBytes(bitmap 0x1000[(0,4)])))"shared written bitmap differs"
 ensure(get(row "shared")"exposed"==s(hexBytes(bitmap 0x1000[(0,8)])))"shared exposed bitmap differs"
 ensure(get(row "code")"read"==s(hexBytes(bitmap codeSize[])) && get(row "code")"written"==s(hexBytes(bitmap codeSize[])) && get(row "code")"exposed"==s(hexBytes(bitmap codeSize[])))"code coverage differs"
 ensure(get(row "exit")"read"==s(hexBytes(bitmap 4[])) && get(row "exit")"written"==s(hexBytes(bitmap 4[])) && get(row "exit")"exposed"==s(hexBytes(bitmap 4[])))"exit coverage differs"
 ensure(get(row "stack")"read"==s(hexBytes(bitmap 32[])) && get(row "stack")"written"==s(hexBytes(bitmap 32[])) && get(row "stack")"exposed"==s(hexBytes(bitmap 32[])))"stack coverage differs"
 observed<-either(fail.N.renderObservationError)pure(N.observeNative ExitSuccess regions(get report "runner"))
 let expectedRows=[(N.regionIdOf r,N.Coverage (bitmap(regionSize r)(if str(get(description r)"id")=="shared"then[(0,8)]else[])) (bitmap(regionSize r)(if str(get(description r)"id")=="shared"then[(0,4)]else[])) (bitmap(regionSize r)(if str(get(description r)"id")=="shared"then[(0,8)]else[])))|r<-regions]
 case N.nativeCoverage observed of
  Just parsed->ensure(parsed==expectedRows)"observation coverage accessor differs"
  Nothing->fail "observation coverage accessor missing"
 B.writeFile path(encodeCanonical plain)
 (code',report')<-runCase runner path
 ensure(code'==0 && get report' "status"==s "passed")("coverage-free case: "++show report')
 ensure(get(get report' "runner")"coverage"==Null)"a case without access_coverage reported coverage"
 (_,_,wire',_)<-loadCase path
 ensure(not(BC.pack "FUJI_NATIVE_V1 a" `B.isPrefixOf` wire'))"coverage-free wire has the marker"
 ensure(not(BC.pack "4000 1000 3 shared" `B.isInfixOf` wire'))"coverage-free wire names region ids"
 refused "access coverage in schema version 1"(set "schema_version"(n 1)covered)
 refused "access coverage declared false"(set "access_coverage"(b False)covered)

defaultWireRegression :: IO ()
defaultWireRegression=do
 (_,_,wire,_)<-loadCase "emulation/fixtures/arithmetic.json"
 ensure(wire==BC.pack(unlines
  ["FUJI_NATIVE_V1","cortex-r5f-arm-le","1004 1080 100 1000"
  ,"fffffffe 5 2004 0 0 0 0 0 0 0 0 0 0 3020 1080 10","4 1 0"
  ,"1004 c 5 010080e0000082e51eff2fe1","1080 4 5 00000000","2004 4 3 00000000"
  ,"3000 20 3 0000000000000000000000000000000000000000000000000000000000000000","1004 c"])) "default fixed wire changed"
-- The schema carries the same bounds as the adapter; drift fails here.
schemaContract :: IO ()
schemaContract=do
 schema<-B.readFile "schemas/native-case.schema.json" >>= jsonRead
 let props=get schema "properties"
     defs=get schema "$defs"
     item=get(get(get(get props "regions")"items")"properties")"initial"
     memory=get(get(get(get props "expected")"properties")"memory")"items"
     expect label actual wanted=ensure(num actual==wanted)(label++" differs from the adapter: "++show actual)
 sliced<-case[o|o<-list(get item "oneOf"),"offset"`elem`keys(get o "properties")] of
   [only]->pure only
   forms->failH("initial must carry exactly one artifact-slice form, saw "++show(length forms))
 expect "$defs/size maximum"(get(get defs "size")"maximum")(toInteger(profileSizeBytes Resource8))
 expect "artifacts maxItems"(get(get props "artifacts")"maxItems")(toInteger artifactCount)
 expect "regions maxItems"(get(get props "regions")"maxItems")(toInteger regionCount)
 expect "functions maxItems"(get(get props "functions")"maxItems")(toInteger functionCount)
 expect "stubs maxItems"(get(get props "stubs")"maxItems")(toInteger stubCount)
 expect "expected memory maxItems"(get(get(get(get props "expected")"properties")"memory")"maxItems")(toInteger memoryCount)
 expect "expected events maxItems"(get(get(get(get props "expected")"properties")"events")"maxItems")(toInteger eventCount)
 expect "instructions maximum"(get(get(get(get props "limits")"properties")"instructions")"maximum")(profileInstructions Resource8)
 expect "wall_ms maximum"(get(get(get(get props "limits")"properties")"wall_ms")"maximum") 10000
 expect "initial offset maximum"(get(get(get sliced "properties")"offset")"maximum")(toInteger(profileSizeBytes Resource8))
 expect "expected offset maximum"(get(get(get memory "properties")"offset")"maximum")(toInteger(profileSizeBytes Resource8))
 expect "expected hex maxLength"(get(get(get memory "properties")"hex")"maxLength")(toInteger(2*profileSizeBytes Resource8))
 let batch=get defs "batch"
 expect "batch cases maxItems"(get(get(get batch "properties")"cases")"maxItems")(toInteger batchCaseCount)
 expect "batch maxJsonBytes"(get batch "maxJsonBytes")(toInteger batchJsonBytes)
 expect "batch maxArtifactBytes"(get batch "maxArtifactBytes")(toInteger batchArtifactBytes)
 expect "batch summary cases maxItems"(get(get(get(get defs "batchSummary")"properties")"cases")"maxItems")(toInteger batchCaseCount)

-- The recording capacity (MAX_RECORDED_EVENTS 512) is a separate engine limit from the 128 public
-- expected-events bound: an execution records far more stub events than a case declares (the
-- 6a24474 regression lowered this to 128, breaking cases that recorded more). A case recording
-- more than 128 events still runs, and the 512th recorded event is admitted while the 513th is
-- refused as stub_contract.
recordingLimitRegressions :: FilePath -> IO ()
recordingLimitRegressions runner=withTemporary "fuji-recording-limit-tests"$ \root->do
 base<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     bl a=0xeb000000 .|. ((0x4000-a-8)`div`4 .&. 0xffffff)
     enc k=B.pack[fromIntegral(word`shiftR`offset)|word<-[0xe1a0400e]++[bl(0x1008+fromIntegral i*4)|i<-[0::Int .. k-1]]++[0xe1a0e004,0xe12fff1e]::[Word32],offset<-[0,8,16,24]]
 forM_[(129,"returned",129),(512,"returned",512),(513,"stub_contract",512)]$ \(k,statusWanted,eventWanted)->do
  let bytes=enc k
  digest<-sha256 bytes
  let codeSize=fromIntegral(B.length bytes)::Integer
      exit=fromIntegral 0x1004+codeSize
      exitH=hex(fromIntegral exit::Word32)
      codeRegion=obj[("id",s "code"),("address",hex 0x1004),("size",n codeSize),("permissions",s "rx"),("initial",obj[("artifact",s "rec"),("offset",n 0),("length",n codeSize)])]
      exitRegion=obj[("id",s "exit"),("address",exitH),("size",n 4),("permissions",s "rx"),("initial",obj[("zero",b True)])]
      stackRegion=obj[("id",s "stack"),("address",hex 0x3000),("size",n 32),("permissions",s "rw"),("initial",obj[("zero",b True)])]
      artifact=obj[("id",s "rec"),("path",s "rec.bin"),("size",n codeSize),("sha256",s digest)]
      registers=merge(get base "registers")[("r4",exitH),("lr",exitH)]
      expected=obj[("status",s "returned"),("registers",obj[("r0",hex 0),("r4",exitH),("lr",exitH),("pc",exitH)]),("memory",arr[]),("events",arr[])]
      stub=obj[("address",hex 0x4000),("inputs",obj[]),("outputs",obj[("r0",hex 0)]),("side_effects",s "registers-only")]
      caseJSON=merge base[("artifacts",arr[artifact]),("entry",hex 0x1004),("exit",exitH),("registers",registers),("regions",arr[codeRegion,exitRegion,stackRegion]),("functions",arr[obj[("address",hex 0x1004),("size",n codeSize)]]),("stubs",arr[stub]),("limits",obj[("instructions",n 100000),("wall_ms",n 10000)]),("expected",expected)]
      path=root </> "rec.json"
  B.writeFile(root </> "rec.bin")bytes
  B.writeFile path(encodeCanonical caseJSON)
  (code,report)<-runCase runner path
  let runnerResult=get report "runner"
  ensure(get runnerResult "status"==s statusWanted)("recording capacity "++show k++" status: "++show report)
  ensure(length(list(get runnerResult "events"))==eventWanted)("recording capacity "++show k++" events: "++show report)

-- Batches

-- A report alone and in a batch differ only in elapsed time, and a wall-budget case also in
-- everything the deadline left open: a stop at the wall leaves the machine wherever the host
-- was, so only the report envelope and the stop reason are comparable between two runs.
hostIndependent :: Value -> Value
hostIndependent report=case get report "runner" of
 Null->report
 result->set "runner"(foldr remove result(if get result "status"==s "wall_budget" then wallDependent else ["elapsed_ns"]))report

-- The runner fields a wall-budget stop fills from how far it ran before the deadline.
wallDependent :: [String]
wallDependent=["elapsed_ns","instructions","trace_total","trace","access_total","accesses","memory_provenance_total","memory_provenance","events","registers","memory","kernel","executed","executed_unobserved","vfp"]

-- A wall-budget report compares by its stop reason alone; an instruction-budget report compares
-- its result, bitmaps included.
wallStopComparison :: IO ()
wallStopComparison=do
 let progress instructions bitmap=obj
      [("instructions",n instructions),("trace_total",n instructions)
      ,("trace",arr[obj[("pc",s "0x00008000"),("instruction",s "0xeafffffe")]|_<-[1..min 64 instructions]])
      ,("access_total",n 0),("accesses",arr[])
      ,("memory_provenance_total",n 0),("memory_provenance",arr[])
      ,("events",arr[])
      ,("registers",obj[("pc",s "0x00008000"),("r0",s(if instructions==0 then "0x00000000" else "0x00000004"))])
      ,("memory",arr[obj[("address",s "0x00009000"),("bytes",s(if instructions==0 then "00000000" else "44332211"))]])
      ,("kernel",obj[("tpidrurw",s(if instructions==0 then "0x00000000" else "0x00000001"))])
      ,("executed",arr[obj[("base",s "0x00008000"),("bytes",s "4"),("executed",s bitmap),("condition_passed",s bitmap),("condition_failed",s "00")]])
      ,("executed_unobserved",arr[])]
     report status progress'=obj[("runner",merge progress'[("wire_version",n 1),("status",s status),("unicorn_error",n 0)])]
     cold=progress 0 "00"
     warm=progress 7542 "01"
 ensure(hostIndependent(report "wall_budget" cold)==hostIndependent(report "wall_budget" warm))"a wall-budget report compared how far it ran"
 ensure(hostIndependent(report "instruction_budget"(progress 3 "07"))/=hostIndependent(report "instruction_budget"(progress 3 "03")))"an instruction-budget report ignored its executed bitmap"
 ensure(hostIndependent(report "wall_budget" cold)/=hostIndependent(report "instruction_budget" cold))"the stop reason did not compare"

collectBatch :: FilePath -> FilePath -> IO (BatchSummary,[CaseReport])
collectBatch runner path=do
 reports<-newIORef[]
 summary<-runBatch runner path(\report->modifyIORef' reports(report:))
 collected<-reverse<$>readIORef reports
 pure(summary,collected)

writeBatchFile :: FilePath -> [(String,FilePath)] -> IO FilePath
writeBatchFile root entries=do
 let path=root</>"batch.json"
 B.writeFile path(encodeCanonical(obj[("schema_version",n 1),("cases",arr[obj[("id",s ident),("path",s file)]|(ident,file)<-entries])]))
 pure path

-- Validates documents against a definition of schemas/native-case.schema.json.
schemaDefinition :: FilePath -> String -> [Value] -> IO ()
schemaDefinition checker definition documents=withTemporary "fuji-batch-schema"$ \root->do
 schema<-canonicalizePath "schemas/native-case.schema.json"
 let wrapper=root</>definition<.>"json"
 B.writeFile wrapper(encodeCanonical(obj[("$schema",s "https://json-schema.org/draft/2020-12/schema"),("$ref",s("file://"++schema++"#/$defs/"++definition))]))
 schemaCheck checker wrapper documents

-- Runs a batch, requires every case's report to equal its report alone and the summary to bind
-- the batch file's SHA256 to each case's id, status and case SHA256 in batch order.
sameAsAlone :: FilePath -> FilePath -> FilePath -> [(String,FilePath)] -> IO (BatchSummary,[CaseReport])
sameAsAlone runner checker root entries=do
 path<-writeBatchFile root entries
 (summary,reports)<-collectBatch runner path
 ensure(map(caseIdText . reportCase)reports==map fst entries)("batch report order: "++show(map(caseIdText . reportCase)reports))
 forM_(zip entries reports)$ \((ident,file),report)->do
  (aloneCode,alone)<-runCase runner(root</>file)
  ensure(reportCode report==aloneCode && hostIndependent(reportValue report)==hostIndependent alone)(ident++": batch report differs from the case alone:\n"++show(reportValue report)++"\n"++show alone)
 digest<-B.readFile path>>=sha256
 let bound r=BatchCase(reportCase r)(caseStatusOf(reportValue r))(reportDigest(reportValue r))
 ensure(summaryBatchDigest summary==Just(DigestHex digest) && summaryStatus summary==BatchComplete && summaryCases summary==map bound reports)("batch summary: "++show summary)
 batchFile<-B.readFile path>>=jsonRead
 schemaDefinition checker "batch"[batchFile]
 schemaDefinition checker "batchSummary"[summaryJson summary]
 pure(summary,reports)

statusesOf :: [CaseReport] -> [(String,String)]
statusesOf reports=[(caseIdText(reportCase r),str(get(reportValue r)"status"))|r<-reports]

-- Every public fixture, positive, refusal and budget alike, with a failing expectation in the middle.
fixtureBatch :: FilePath -> FilePath -> IO Int
fixtureBatch runner checker=withTemporary "fuji-batch-fixtures"$ \root->do
 names<-sort.filter((`elem`[".json",".bin"]).takeExtension)<$>listDirectory "emulation/fixtures"
 forM_ names$ \name->copyFile("emulation/fixtures"</>name)(root</>name)
 cases<-forM[name|name<-names,takeExtension name==".json"]$ \name->do
  fixture<-B.readFile(root</>name)>>=jsonRead
  pure(str(get fixture "id"),name)
 arithmetic<-B.readFile(root</>"arithmetic.json")>>=jsonRead
 B.writeFile(root</>"expectation-mismatch.json")(encodeCanonical(merge arithmetic[("id",s "expectation-mismatch"),("expected",set "registers"(obj[("r0",s "0x00000004")])(get arithmetic "expected"))]))
 let (early,late)=splitAt(length cases`div`2)cases
     entries=early++[("expectation-mismatch","expectation-mismatch.json")]++late
 (summary,reports)<-sameAsAlone runner checker root entries
 ensure(not(batchPassed summary) && statusesOf reports==[(ident,if ident=="expectation-mismatch" then "failed" else "passed")|(ident,_)<-entries])("fixture batch statuses: "++show(statusesOf reports))
 pure(length entries)

hexWord :: Word32 -> Value
hexWord value=s("0x"++replicate(8-length text)'0'++text) where text=showHex value ""

wordBytes :: [Word32] -> B.ByteString
wordBytes ws=B.pack[fromIntegral(w`shiftR`k)|w<-ws,k<-[0,8,16,24]]

-- One function of code at 0x8000, a data word at 0x9000 seeded with 0x11223344 from the shared
-- seed.bin, the exit at 0xa000 and a 32-byte stack below SP 0xb020. Unnamed registers start at
-- zero and CPSR at 0x10.
isolationCase :: FilePath -> String -> [Word32] -> [(String,Word32)] -> (Integer,Integer) -> Value -> IO (String,FilePath)
isolationCase root ident code initial(instructions,wallMs)expected=do
 let seed=wordBytes[0x11223344]
     bytes=wordBytes code
     size=toInteger(B.length bytes)
 B.writeFile(root</>"seed.bin")seed
 B.writeFile(root</>ident<.>"bin")bytes
 seedDigest<-sha256 seed
 digest<-sha256 bytes
 let region name address size' permissions initial'=obj[("id",s name),("address",hexWord address),("size",n size'),("permissions",s permissions),("initial",initial')]
     slice artifact len=obj[("artifact",s artifact),("offset",n 0),("length",n len)]
     zero=obj[("zero",b True)]
     registers=merge(obj([("r"++show i,hexWord 0)|i<-[0..12::Int]]++[("sp",hexWord 0xb020),("lr",hexWord 0xa000),("cpsr",hexWord 0x10)]))[(k,hexWord v)|(k,v)<-initial]
     fixture=obj
      [("schema_version",n 1),("id",s ident),("origin",s "synthetic"),("provenance",s "NativeTests.hs: batch isolation control")
      ,("cpu",obj[("architecture",s "arm"),("model",s "cortex-r5f"),("mode",s "arm"),("endian",s "little")])
      ,("artifacts",arr[obj[("id",s "code"),("path",s(ident<.>"bin")),("size",n size),("sha256",s digest)],obj[("id",s "seed"),("path",s "seed.bin"),("size",n 4),("sha256",s seedDigest)]])
      ,("entry",hexWord 0x8000),("exit",hexWord 0xa000),("registers",registers)
      ,("regions",arr[region "code" 0x8000 size "rx"(slice "code" size),region "data" 0x9000 4 "rw"(slice "seed" 4),region "exit" 0xa000 4 "rx" zero,region "stack" 0xb000 32 "rw" zero])
      ,("functions",arr[obj[("address",hexWord 0x8000),("size",n size)]]),("stubs",arr[])
      ,("limits",obj[("instructions",n instructions),("wall_ms",n wallMs)]),("expected",expected)
      ,("exclusions",arr[s "batch isolation control"])]
 B.writeFile(root</>ident<.>"json")(encodeCanonical fixture)
 pure(ident,ident<.>"json")

expectation :: String -> [(String,Word32)] -> [String] -> Value
expectation status registers memory=obj[("status",s status),("registers",obj[(k,hexWord v)|(k,v)<-registers]),("memory",arr[obj[("region",s "data"),("offset",n 0),("hex",s m)]|m<-memory]),("events",arr[])]

-- The largest wall_ms the runner admits, for cases that must finish on a loaded host.
finishingWallMs :: Integer
finishingWallMs=10000

writerCase, readerCase :: Integer -> FilePath -> IO (String,FilePath)
-- STR r0,[r2]: stores 0xdeadbeef over the seed.
writerCase wallMs root=isolationCase root "writer"[0xe5820000,0xe12fff1e][("r0",0xdeadbeef),("r2",0x9000)](100,wallMs)(expectation "returned"[("r0",0xdeadbeef),("pc",0xa000)]["efbeadde"])
-- LDR r1,[r2]: reads its own seed.
readerCase wallMs root=isolationCase root "reader"[0xe5921000,0xe12fff1e][("r2",0x9000)](100,wallMs)(expectation "returned"[("r1",0x11223344),("pc",0xa000)][])

-- Each case would observe a different result if anything of an earlier case carried over.
isolationBatch :: FilePath -> FilePath -> IO ()
isolationBatch runner checker=withTemporary "fuji-batch-isolation"$ \root->do
 entries<-sequence
  [ writerCase finishingWallMs root
  , readerCase finishingWallMs root
  -- MOVS r0,#0 sets Z; MVN r12,#0 and MOV r5,#0x55 change two more registers.
  , isolationCase root "dirty"[0xe3b00000,0xe3e0c000,0xe3a05055,0xe12fff1e][("r0",7)](100,finishingWallMs)(expectation "returned"[("r0",0),("r5",0x55),("r12",0xffffffff),("cpsr",0x40000010)][])
  -- ADDEQ r0,r0,#1 and MOVNE r5,#7 under its own Z=0.
  , isolationCase root "flags"[0x02800001,0x13a05007,0xe12fff1e][("r0",0x10)](100,finishingWallMs)(expectation "returned"[("r0",0x10),("r5",7),("r12",0),("cpsr",0x10)][])
  , isolationCase root "exhaust-instructions"[0xeafffffe][](1000,finishingWallMs)(expectation "instruction_budget"[("pc",0x8000)][])
  -- Three instructions under a budget of exactly three.
  , isolationCase root "exact-budget"[0xe3a00001,0xe2800002,0xe12fff1e][](3,finishingWallMs)(expectation "returned"[("r0",3),("pc",0xa000)][])
  -- Expects the writer's word; reading its own seed fails it.
  , isolationCase root "expects-carried-value"[0xe5921000,0xe12fff1e][("r2",0x9000)](100,finishingWallMs)(expectation "returned"[("r1",0xdeadbeef)][])
  , isolationCase root "exhaust-wall"[0xeafffffe][](4000000,1)(expectation "wall_budget"[("pc",0x8000)][])
  -- MOVW/MOVT r0,#250000, then SUBS/BNE to zero: 500,003 instructions under exactly that budget.
  , isolationCase root "countdown"[0xe30d0090,0xe3400003,0xe2500001,0x1afffffd,0xe12fff1e][](500003,finishingWallMs)(expectation "returned"[("r0",0),("cpsr",0x60000010),("pc",0xa000)][])
  ]
 (summary,reports)<-sameAsAlone runner checker root entries
 ensure(not(batchPassed summary) && statusesOf reports==[(ident,if ident=="expects-carried-value" then "failed" else "passed")|(ident,_)<-entries])("isolation statuses: "++show(statusesOf reports))

-- A whole-process failure fails the batch at the case whose frame was due; a runner refusal of
-- the batch framing fails no case.
batchFailures :: FilePath -> FilePath -> IO ()
batchFailures runner checker=withTemporary "fuji-batch-failures"$ \root->do
 entries<-sequence[writerCase finishingWallMs root,readerCase finishingWallMs root]
 path<-writeBatchFile root entries
 -- The hanging runner reaches the writer's host deadline, so that batch keeps a short wall_ms.
 let hangRoot=root</>"hang"
 createDirectory hangRoot
 hangPath<-sequence[writerCase 1000 hangRoot,readerCase 1000 hangRoot]>>=writeBatchFile hangRoot
 let substitute name script batch=do
      let file=root</>name
      BC.writeFile file(BC.pack script)
      setFileMode file 0o700
      collectBatch file batch
     statuses summary=map batchCaseStatus(summaryCases summary)
 (hang,hangReports)<-substitute "hanging-runner" "#!/bin/sh\ncat >/dev/null\nprintf 'FUJI_NATIVE_BATCH_CASE 0 1\\n'\ntrap '' TERM\nsleep 30\n" hangPath
 ensure(summaryStatus hang==BatchHostTimeout && summaryFailedCase hang==Just(CaseId "writer") && statuses hang==[CaseHostTimeout,CaseNotRun]
  && statusesOf hangReports==[("writer","host_timeout")] && "FUJI_NATIVE_BATCH_CASE 0 1"`isInfixOf`str(get(reportValue(head hangReports))"stdout"))("hanging runner: "++show hang)
 real<-canonicalizePath runner
 (crash,crashReports)<-substitute "crashing-runner"("#!/bin/sh\n'"++real++"' --batch | { IFS= read -r header; printf '%s\\n' \"$header\"; IFS= read -r observation; printf '%s\\n' \"$observation\"; }\nkill -SEGV $$\n")path
 ensure(summaryStatus crash==BatchRunnerFailure && summaryFailedCase crash==Just(CaseId "reader") && summaryRunnerExit crash==Just(ExitFailure(-11))
  && statusesOf crashReports==[("writer","passed"),("reader","runner_failure")])("crashing runner: "++show crash)
 (refusal,refusalReports)<-substitute "refusing-runner" "#!/bin/sh\ncat >/dev/null\nprintf 'FUJI_NATIVE_BATCH_INVALID substitute refusal\\n'\nexit 1\n" path
 ensure(summaryStatus refusal==BatchInvalid && summaryFailedCase refusal==Nothing && statuses refusal==[CaseNotRun,CaseNotRun] && null refusalReports
  && fmap("substitute refusal"`isInfixOf`)(summaryReason refusal)==Just True)("refusing runner: "++show refusal)
 schemaDefinition checker "batchSummary"(map summaryJson[hang,crash,refusal])
 reader<-sharedArtifactReader
 admitted<-forM entries(\(ident,file)->snd<$>admitCase reader(BatchEntry(CaseId ident)(root</>file)))
 let artifacts=batchArtifacts admitted
     index=M.fromList(zip(map artifactDigest artifacts)[0..])
     bodies=map(batchBody index)admitted
     frameHeaders out=[line|(i,line)<-zip[0::Int ..](BC.lines out),even i]
     runWire label wire=do
      (timed,exit,out,_)<-runBounded 120000000(64*1024*1024)runner["--batch"]wire
      ensure(not timed)(label++": runner timed out")
      pure(exit,out)
     refusedWire label wire=do
      (exit,out)<-runWire label wire
      ensure(exit==ExitFailure 1 && BC.pack "FUJI_NATIVE_BATCH_INVALID "`B.isPrefixOf`out)(label++": "++BC.unpack(B.take 4096 out))
     ranWire label count wire=do
      (exit,out)<-runWire label wire
      ensure(exit==ExitSuccess && frameHeaders out==map BC.pack(["FUJI_NATIVE_BATCH_CASE "++show k++" 0"|k<-[0..count-1]]++["FUJI_NATIVE_BATCH_END "++show count]))(label++": "++BC.unpack(B.take 4096 out))
 -- The runner reports a case whose slice names an artifact index equal to the artifact count as
 -- that case's invalid_case.
 let seedSlice=BC.pack(" s "++show(head[i|(i,artifact)<-zip[0::Int ..]artifacts,artifactBytes artifact==wordBytes[0x11223344]])++" 0 4")
     replaceSlice body=let (before,after)=B.breakSubstring seedSlice body in before<>BC.pack(" s "++show(length artifacts)++" 0 4")<>B.drop(B.length seedSlice)after
     wire=BL.toStrict(batchWire DefaultMemory artifacts[head bodies,replaceSlice(bodies!!1)])
 ensure(seedSlice`B.isInfixOf`(bodies!!1))("reader body lacks the seed slice: "++BC.unpack(bodies!!1))
 (exit,out)<-runWire "per-case wire refusal" wire
 observations<-mapM jsonRead[line|(i,line)<-zip[0::Int ..](BC.lines out),odd i,i<4]
 ensure(exit==ExitSuccess && frameHeaders out==map BC.pack["FUJI_NATIVE_BATCH_CASE 0 0","FUJI_NATIVE_BATCH_CASE 1 1","FUJI_NATIVE_BATCH_END 2"]
  && map(`get`"status")observations==[s "returned",s "invalid_case"])("per-case wire refusal: "++BC.unpack out)
 forM_[BC.pack "FUJI_NATIVE_BATCH_V2"<>B.drop 20 wire,B.take(B.length wire-8)wire,BC.pack "FUJI_NATIVE_BATCH_V1\n0 0\n",wire<>BC.pack "trailing\n"]$
  refusedWire "batch framing refusal"
 -- The runner's own batch limits: the case count and the distinct artifact bytes.
 let writerBody=head bodies
 ranWire "case count at the limit"batchCaseCount(BL.toStrict(batchWire DefaultMemory artifacts(replicate batchCaseCount writerBody)))
 refusedWire "case count past the limit"(BL.toStrict(batchWire DefaultMemory artifacts(replicate(batchCaseCount+1)writerBody)))
 let used=sum(map(B.length . artifactBytes)artifacts)
     full=B.replicate sizeBytes 0x5a
     padding extra=let room=batchArtifactBytes-used+extra; (whole,part)=room`divMod`sizeBytes in replicate whole full++[B.replicate part 0x5a|part>0]
     padded extra=BL.toStrict(batchWire DefaultMemory(artifacts++[Artifact(ArtifactDigest "padding")bytes|bytes<-padding extra])[writerBody])
 ranWire "artifact bytes at the limit"1(padded 0)
 refusedWire "artifact bytes past the limit"(padded 1)

-- The batch limits admit a batch at each limit and refuse one past it.
batchLimits :: FilePath -> IO ()
batchLimits runner=withTemporary "fuji-batch-limits"$ \root->do
 let refused label path=do
      (summary,reports)<-collectBatch runner path
      ensure(summaryStatus summary==BatchInvalid && null reports)(label++" past the limit: "++show summary)
     admitted label path=do
      (summary,_)<-collectBatch runner path
      ensure(summaryStatus summary==BatchComplete)(label++" at the limit: "++show summary)
     missing count=[("c"++show i,"missing-"++show i<.>"json")|i<-[1..count]]
 writeBatchFile root(missing batchCaseCount)>>=admitted "case count"
 writeBatchFile root(missing(batchCaseCount+1))>>=refused "case count"
 let sparse name size=B.writeFile(root</>name)B.empty>>setFileSize(root</>name)(fromIntegral size)
     sized=[("j"++show i,"j"++show i<.>"json")|i<-[1..16::Int]]
 path<-writeBatchFile root sized
 batchSize<-B.length<$>B.readFile path
 forM_(init sized)$ \(_,file)->sparse file caseBytes
 let lastSize=batchJsonBytes-15*caseBytes-batchSize
 sparse(snd(last sized))lastSize>>admitted "JSON bytes" path
 sparse(snd(last sized))(lastSize+1)>>refused "JSON bytes" path
 -- Distinct artifact bytes read: the writer's 8 code bytes and 4 seed bytes, plus one declared,
 -- unsliced blob per case. The last case's blob copies the first one's bytes under another path,
 -- which adds nothing.
 (_,writerFile)<-writerCase finishingWallMs root
 writer<-B.readFile(root</>writerFile)>>=jsonRead
 let blobs=batchArtifactBytes`div`sizeBytes
     blobCase i size=do
      let ident="blob"++show i; artifact=ident<.>"bin"
      B.writeFile(root</>artifact)(B.pack(map fromIntegral[i`div`256,i`mod`256]))
      setFileSize(root</>artifact)(fromIntegral size)
      blobCopy ident artifact size
     blobCopy ident artifact size=do
      digest<-B.readFile(root</>artifact)>>=sha256
      let fixture=merge writer[("id",s ident),("artifacts",arr(list(get writer "artifacts")++[obj[("id",s "blob"),("path",s artifact),("size",n(toInteger size)),("sha256",s digest)]]))]
      B.writeFile(root</>ident<.>"json")(encodeCanonical fixture)
      pure(ident,ident<.>"json")
     sizedBlobs lastSize=do
      full<-forM[1..blobs-1]$ \i->blobCase i sizeBytes
      final<-blobCase blobs lastSize
      copyFile(root</>"blob1.bin")(root</>"copy.bin")
      copied<-blobCopy "copy""copy.bin"sizeBytes
      pure(full++[final,copied])
 sizedBlobs(sizeBytes-12)>>=writeBatchFile root>>=admitted "artifact bytes"
 sizedBlobs(sizeBytes-11)>>=writeBatchFile root>>=refused "artifact bytes"

-- The owned-case batch API yields each case's observation as loadObserved does alone.
ownedBatchApi :: FilePath -> IO ()
ownedBatchApi runner=withTemporary "fuji-owned-batch"$ \root->do
 let spec ident code initial expected memory=O.CaseSpec
      { O.caseId=ident
      , O.caseProvenance="NativeTests.hs: owned batch API"
      , O.caseExclusion="batch API control"
      , O.caseEntry=N.GuestAddress 0x8000
      , O.caseExit=N.GuestAddress 0xa000
      , O.caseRegions=
         [ O.mkRegion(N.RegionId "code")(N.GuestAddress 0x8000)(4*length code)O.ReadExecute(O.assemble code)
         , O.mkRegion(N.RegionId "data")(N.GuestAddress 0x9000)4 O.ReadWrite(O.word32le 0x11223344)
         , O.mkRegion(N.RegionId "exit")(N.GuestAddress 0xa000)4 O.ReadExecute(B.replicate 4 0)
         , O.mkRegion(N.RegionId "stack")(N.GuestAddress 0xb000)32 O.ReadWrite(B.replicate 32 0)
         ]
      , O.caseFunctions=[(N.GuestAddress 0x8000,4*fromIntegral(length code))]
      , O.caseInitial=[(r,fromMaybe 0(lookup r initial))|r<-[N.R0 .. N.R12]]++[(N.Sp,0xb020),(N.Lr,0xa000),(N.Cpsr,0x10)]
      , O.caseExpectedStatus=N.Returned
      , O.caseExpectedRegisters=expected
      , O.caseExpectedMemory=memory
      , O.caseIgnoredMemory=[]
      , O.caseCp14Identity=Nothing
      , O.caseKernel=Nothing
      }
     writer=spec "writer"[0xe5820000,0xe12fff1e][(N.R0,0xdeadbeef),(N.R2,0x9000)][(N.R0,0xdeadbeef)][(N.RegionId "data",O.word32le 0xdeadbeef)]
     specs=
      [ writer
      , spec "reader"[0xe5921000,0xe12fff1e][(N.R2,0x9000)][(N.R1,0x11223344)][]
      ]
 let cacheBytes=B.replicate(0x420000-4)0x5a<>O.word32le 0x11223344
     cache=O.mkRegion(N.RegionId "cache")(N.GuestAddress 0x80000000)0x420000 O.ReadOnly cacheBytes
     resourceBase=spec "whole-cache"[0xe5921000,0xe12fff1e][(N.R2,0x8041fffc)][(N.R1,0x11223344)][]
     resource=resourceBase{O.caseRegions=O.caseRegions resourceBase++[cache]}
 resourcePath<-O.writeCaseWithProfile Resource8(root</>"resource")resource
 (resourceValue,_,resourceWire,_)<-loadCase resourcePath
 ensure(BC.pack "FUJI_NATIVE_RESOURCE8_V1\n"`B.isPrefixOf`resourceWire) "whole cache resource header differs"
 observed<-O.loadObserved runner resourcePath
 ensure(O.registerValue observed N.R1==0x11223344) "whole cache high-address read differs"
 let scriptPath=takeDirectory resourcePath</>"script.json"
     ignored=obj[("region",s "stack"),("offset",n 0),("length",n 8)]
     scripted=set "expected"(set "ignored_memory"(arr[ignored])(get resourceValue "expected"))resourceValue
 B.writeFile scriptPath(encodeCanonical scripted)
 (_,_,scriptWire,_)<-loadCase scriptPath
 ensure(BC.pack "FUJI_NATIVE_RESOURCE8_SCRIPT_V1\n"`B.isPrefixOf`scriptWire) "resource script header differs"
 let refused label value=do
      let path=takeDirectory resourcePath</>"refused.json"
      B.writeFile path(encodeCanonical value)
      result<-try(loadCase path)::IO(Either SomeException(Value,[Region],B.ByteString,[(String,Value)]))
      ensure(case result of Left _->True;_->False)(label++" was admitted")
     cacheIndex=length(O.caseRegions resourceBase)
 refused "default whole cache"(remove "memory_profile" resourceValue)
 refused "unknown profile"(set "memory_profile"(s "resource16")resourceValue)
 refused "null profile"(set "memory_profile" Null resourceValue)
 refused "region overflow"(modifyAt "regions" cacheIndex(set "address"(s "0xffc00000"))resourceValue)
 refused "mapped aggregate"(modifyAt "regions" cacheIndex(set "size"(n(8*1024*1024)))resourceValue)
 refused "region limit"(modifyAt "regions" cacheIndex(set "size"(n(8*1024*1024+1)))resourceValue)
 refused "writable executable cache"(modifyAt "regions" cacheIndex(set "permissions"(s "rwx"))resourceValue)
 refused "executable high cache"(modifyAt "regions" cacheIndex(set "permissions"(s "rx"))resourceValue)
 resourceBatch<-O.writeBatchWithProfile Resource8(root</>"resource-batch")[resource,writer]
 let defaultPath=takeDirectory resourceBatch</>"writer.case.json"
 defaultValue<-B.readFile defaultPath>>=jsonRead
 B.writeFile defaultPath(encodeCanonical(remove "memory_profile" defaultValue))
 batchObservations<-O.loadObservedBatch runner resourceBatch
 ensure(map fst batchObservations==[CaseId "whole-cache",CaseId "writer"]) "resource batch observations missing"
 alone<-forM specs$ \one->O.writeCase(root</>"alone"</>O.caseId one)one>>=O.loadObserved runner
 batched<-O.writeBatch(root</>"batch")specs>>=O.loadObservedBatch runner
 ensure(batched==zip(map(CaseId . O.caseId)specs)alone)("owned batch observations differ from single-case observations: "++show batched)
 -- A case without an observation fails the call after the batch, naming it.
 let broken=(spec "broken"[0xe12fff1e][][(N.R0,0)][]){O.caseFunctions=[(N.GuestAddress 0x7000,4)]}
 failed<-try(O.writeBatch(root</>"failing")(specs++[broken])>>=O.loadObservedBatch runner>>=evaluate . length)
 case failed of
  Left(e::SomeException)->ensure("broken: invalid_case"`isInfixOf`show e)("loadObservedBatch failure names: "++show e)
  Right _->failH "loadObservedBatch returned for a batch with an invalid case"
 let packed=(spec "packed"[0xe5921000,0xe12fff1e][(N.R2,0x380000)][(N.R1,0x15151515)][])
       { O.caseRegions=
          [r|r<-O.caseRegions(spec "packed"[0xe5921000,0xe12fff1e][][][]),N.regionIdOf(O.caseRegion r)/=N.RegionId "data"]
          ++[O.mkRegion(N.RegionId("payload"++show i))(N.GuestAddress(0x100000+0x20000*fromIntegral i))(100*1024)O.ReadOnly(B.replicate(100*1024)(fromIntegral(i+1)))|i<-[0..20::Int]]
       }
 packedPath<-O.writeBatch(root</>"packed")[packed]
 packedBatch<-B.readFile packedPath>>=jsonRead
 packedCase<-case list(get packedBatch "cases") of
  [entry]->pure(root</>"packed"</>str(get entry "path"))
  _->failH "packed batch case count differs"
 (_,regions,_,_)<-loadCase packedCase
 forM_[0..20::Int]$ \i->
  ensure([regionBytes r|r<-regions,N.regionIdOf r==N.RegionId("payload"++show i)]==[B.replicate(100*1024)(fromIntegral(i+1))])("packed payload differs: "++show i)
 packedObserved<-O.loadObservedBatch runner packedPath
 ensure(map(N.lookupRegister N.R1 . snd)packedObserved==[Just 0x15151515])"packed last-region read differs"

-- Two lock-acquisition shapes and a spin that clears the monitor, all on one held word, share one
-- outcome and compare equal with PC and the CPSR flags excluded; spinning on another held word,
-- returning and stopping differ; a plain case's budget overrun stays a refusal; bank stores that
-- differ only in value differ; a bank store's barrier precedes it in the order.
kernelOutcomes :: FilePath -> IO ()
kernelOutcomes runner=withTemporary "fuji-kernel-outcomes"$ \root->do
 let acquire=[0xe1921f9f,0xe3510000,0x1afffffc,0xe3a01001,0xe1823f91,0xe3530000,0x1afffff8,0xe12fff1e]
     kernel=O.KernelCase{O.kernelLimit=O.InstructionLimit 50,O.kernelStop=Just(N.GuestAddress 0xa100),O.kernelTpidrurw=Nothing,O.kernelCpacr=Nothing,O.kernelFpexc=Nothing,O.kernelUncompared=[N.Pc,N.Cpsr],O.kernelStackContexts=[],O.kernelCache=Nothing,O.kernelProvenanceRows=Nothing}
     spec ident code lock word status=O.CaseSpec
      { O.caseId=ident
      , O.caseProvenance="NativeTests.hs: kernel-case outcomes"
      , O.caseExclusion="outcome API control"
      , O.caseEntry=N.GuestAddress 0x8000
      , O.caseExit=N.GuestAddress 0xa000
      , O.caseRegions=
         [ O.mkRegion(N.RegionId "code")(N.GuestAddress 0x8000)(4*length code)O.ReadExecute(O.assemble code)
         , O.mkRegion(N.RegionId "lock")(N.GuestAddress 0x9000)8 O.ReadWrite(O.assemble lock)
         , O.mkRegion(N.RegionId "exit")(N.GuestAddress 0xa000)4 O.ReadExecute(B.replicate 4 0)
         , O.mkRegion(N.RegionId "stop")(N.GuestAddress 0xa100)4 O.ReadExecute(B.replicate 4 0)
         , O.mkRegion(N.RegionId "bank")(N.GuestAddress 0xfffb30cc)4 O.Device(B.replicate 4 0)
         , O.mkRegion(N.RegionId "stack")(N.GuestAddress 0xb000)32 O.ReadWrite(B.replicate 32 0)
         ]
      , O.caseFunctions=[(N.GuestAddress 0x8000,4*fromIntegral(length code))]
      , O.caseInitial=[(r,case r of N.R2->word;N.R3->0xfffb30cc;_->0)|r<-[N.R0 .. N.R12]]++[(N.Sp,0xb020),(N.Lr,0xa000),(N.Cpsr,0xd3)]
      , O.caseExpectedStatus=status
      , O.caseExpectedRegisters=[(N.Sp,0xb020)]
      , O.caseExpectedMemory=[]
      , O.caseIgnoredMemory=[]
      , O.caseCp14Identity=Nothing
      , O.caseKernel=Just kernel
      }
     specs=
      [ spec "spin"acquire[1,1]0x9000 N.InstructionBudget
      , spec "spin-after-nop"(0xe320f000:acquire)[1,1]0x9000 N.InstructionBudget
      , spec "spin-other-word"acquire[1,1]0x9004 N.InstructionBudget
      , spec "free"acquire[0,1]0x9000 N.Returned
      , spec "stopped"[0xeb00083e][0,0]0x9000 N.StopAddress
      , spec "notify"[0xf57ff04f,0xe5831000,0xe12fff1e][0,0]0x9000 N.Returned
      , spec "spin-clrex"[0xe1921f9f,0xf57ff01f,0xe3510000,0x1afffffb,0xe12fff1e][1,1]0x9000 N.InstructionBudget
      , spec "bank-twice-same"[0xe3a01401,0xe5831000,0xe5831000,0xe3a04502,0xe12fff1e][0,0]0x9000 N.Returned
      , spec "bank-twice-different"[0xe3a04502,0xe5834000,0xe3a01401,0xe5831000,0xe12fff1e][0,0]0x9000 N.Returned
      ]
 observed<-map snd<$>(O.writeBatch root specs>>=O.loadObservedBatch runner)
 let outcomes=zipWith O.caseOutcome specs observed
     held address=O.OutcomeNoReturnWithin(O.InstructionLimit 50)(Just(N.GuestAddress address))
 ensure(outcomes==[held 0x9000,held 0x9000,held 0x9004,O.OutcomeReturned,O.OutcomeStopped(N.GuestAddress 0xa100),O.OutcomeReturned,held 0x9000,O.OutcomeReturned,O.OutcomeReturned])("kernel outcomes: "++show outcomes)
 let spinSpec=specs!!0; spin=observed!!0
     compared=O.compareKernelCase spinSpec spin
 ensure(compared(observed!!1)==[])("equal spins differ: "++show(compared(observed!!1)))
 ensure(O.OutcomeDiffers(held 0x9000)(held 0x9004)`elem`compared(observed!!2) && O.KernelRegisterDiffers N.R2`elem`compared(observed!!2))("spins on different words: "++show(compared(observed!!2)))
 -- A spin that clears the monitor keeps the reserved word in its outcome.
 ensure(compared(observed!!6)==[])("a spin with clrex differs: "++show(compared(observed!!6)))
 ensure(O.caseOutcome spinSpec{O.caseKernel=Nothing}spin==O.OutcomeRefused N.InstructionBudget)"a plain case's budget overrun is a refusal"
 ensure(O.compareKernelCase spinSpec{O.caseKernel=Nothing}spin spin==[O.NotKernelCase])"comparing a plain case"
 -- Equal final bank bytes, equal write addresses, different stored values.
 let twice=O.compareKernelCase(specs!!7)(observed!!7)(observed!!8)
 ensure(twice==[O.WritesDiffer])("bank writes with different values: "++show twice)
 -- With CPSR uncompared only its flags drop: an I change differs, a C change does not.
 let withCpsr change observation=observation{N.nativeRegisters=M.adjust change N.Cpsr(N.nativeRegisters observation)}
 ensure(compared(withCpsr(`xor`0x80)spin)==[O.KernelRegisterDiffers N.Cpsr])("CPSR I change: "++show(compared(withCpsr(`xor`0x80)spin)))
 ensure(compared(withCpsr(`xor`0x20000000)spin)==[])("CPSR C change: "++show(compared(withCpsr(`xor`0x20000000)spin)))
 let order=N.nativeKernel(observed!!5)>>=N.observedOrder
 ensure(order==Just[N.OrderedBarrier N.Dsb,N.OrderedWrite(N.Write(N.GuestAddress 0xfffb30cc)(N.WriteBytes 4))(N.WriteValue 0)])("kernel order: "++show order)

-- 5000 ordered stores through the real runner: a kernel case declaring 8192 provenance rows
-- observes all of them in order; without the declaration the order is truncated.
provenanceRetention :: FilePath -> IO ()
provenanceRetention runner=withTemporary "fuji-provenance-retention"$ \root->do
 let storeLoop=[0xe5821000,0xe2811001,0xe1510003,0x1afffffb,0xe12fff1e]
     spec ident rows=O.CaseSpec
      { O.caseId=ident
      , O.caseProvenance="NativeTests.hs: declared provenance retention"
      , O.caseExclusion="retention control"
      , O.caseEntry=N.GuestAddress 0x8000
      , O.caseExit=N.GuestAddress 0xa000
      , O.caseRegions=
         [ O.mkRegion(N.RegionId "code")(N.GuestAddress 0x8000)(4*length storeLoop)O.ReadExecute(O.assemble storeLoop)
         , O.mkRegion(N.RegionId "data")(N.GuestAddress 0x9000)4 O.ReadWrite(B.replicate 4 0)
         , O.mkRegion(N.RegionId "exit")(N.GuestAddress 0xa000)4 O.ReadExecute(B.replicate 4 0)
         , O.mkRegion(N.RegionId "stack")(N.GuestAddress 0xb000)32 O.ReadWrite(B.replicate 32 0)
         ]
      , O.caseFunctions=[(N.GuestAddress 0x8000,4*fromIntegral(length storeLoop))]
      , O.caseInitial=[(r,case r of N.R2->0x9000;N.R3->5000;_->0)|r<-[N.R0 .. N.R12]]++[(N.Sp,0xb020),(N.Lr,0xa000),(N.Cpsr,0xd3)]
      , O.caseExpectedStatus=N.Returned
      , O.caseExpectedRegisters=[(N.Sp,0xb020)]
      , O.caseExpectedMemory=[]
      , O.caseIgnoredMemory=[]
      , O.caseCp14Identity=Nothing
      , O.caseKernel=Just O.KernelCase{O.kernelLimit=O.InstructionLimit 30000,O.kernelStop=Nothing,O.kernelTpidrurw=Nothing,O.kernelCpacr=Nothing,O.kernelFpexc=Nothing,O.kernelUncompared=[],O.kernelStackContexts=[],O.kernelCache=Nothing,O.kernelProvenanceRows=rows}
      }
 observed<-map snd<$>(O.writeBatch root[spec "declared"(Just(O.ProvenanceRows 8192)),spec "default"Nothing]>>=O.loadObservedBatch runner)
 let order observation=N.nativeKernel observation>>=N.observedOrder
     stores=[N.OrderedWrite(N.Write(N.GuestAddress 0x9000)(N.WriteBytes 4))(N.WriteValue value)|value<-[0..4999]]
 ensure(map N.nativeStatus observed==[N.Returned,N.Returned])("retention statuses: "++show(map N.nativeStatus observed))
 ensure(order(observed!!0)==Just stores)"a declared retention loses ordered stores"
 ensure(order(observed!!1)==Nothing && N.provenanceCount(N.nativeProvenance(observed!!1))==N.ProvenanceTotal 5000)"an undeclared retention is not truncated at 4096 rows"

-- Kernel cases with a device span and cache registers through the real runner: identical code has
-- equal platform orders; a wrong device value, swapped device writes, and a wrong, missing or
-- differently-operanded maintenance operation each differ. Cache words without a declaration and a
-- CCSIDR read at an undeclared selector stop; device spans outside the banks or off word alignment
-- and malformed cache declarations are invalid in both the adapter and the runner.
platformOrderRegressions :: FilePath -> FilePath -> IO ()
platformOrderRegressions runner checker=withTemporary "fuji-platform-order"$ \root->do
 let deviceBase=0xfffb3080::Word32
     at=N.GuestAddress . fromIntegral
     cache=O.CacheRegisters{O.cacheSctlr=0x00c50878,O.cacheClidr=0x09200003,O.cacheCsselr=0,O.cacheCcsidr=[(0,0x700fe01a),(1,0x201fe01a)]}
     kernel declared=O.KernelCase{O.kernelLimit=O.InstructionLimit 64,O.kernelStop=Nothing,O.kernelTpidrurw=Nothing,O.kernelCpacr=Nothing,O.kernelFpexc=Nothing,O.kernelUncompared=[],O.kernelStackContexts=[],O.kernelCache=declared,O.kernelProvenanceRows=Nothing}
     seeds=[(N.R0,0x9000),(N.R1,0x11),(N.R2,0x22),(N.R3,deviceBase),(N.R4,0x9040),(N.R6,1)]
     spec ident declared code=O.CaseSpec
      { O.caseId=ident
      , O.caseProvenance="NativeTests.hs: platform order"
      , O.caseExclusion="platform-order API control"
      , O.caseEntry=at 0x8000
      , O.caseExit=at 0xa000
      , O.caseRegions=
         [ O.mkRegion(N.RegionId "code")(at 0x8000)(4*length code)O.ReadExecute(O.assemble code)
         , O.mkRegion(N.RegionId "exit")(at 0xa000)4 O.ReadExecute(B.replicate 4 0)
         , O.mkRegion(N.RegionId "bank")(at deviceBase)16 O.Device(O.assemble[0,0,0x5a5a1234,0])
         , O.mkRegion(N.RegionId "stack")(at 0xb000)32 O.ReadWrite(B.replicate 32 0)
         ]
      , O.caseFunctions=[(at 0x8000,4*fromIntegral(length code))]
      , O.caseInitial=[(r,fromMaybe 0(lookup r seeds))|r<-[N.R0 .. N.R12]]++[(N.Sp,0xb020),(N.Lr,0xa000),(N.Cpsr,0xd3)]
      , O.caseExpectedStatus=N.Returned
      , O.caseExpectedRegisters=[(N.Sp,0xb020)]
      , O.caseExpectedMemory=[(N.RegionId "bank",O.assemble[0x11,0x22,0x5a5a1234,0])]
      , O.caseIgnoredMemory=[]
      , O.caseCp14Identity=Nothing
      , O.caseKernel=Just(kernel declared)
      }
     -- ldr r5,[r3,#8]; mcr p15,2,r6,c0,c0,0 (CSSELR); isb; mrc p15,1,r7,c0,c0,0 (CCSIDR)
     prologue=[0xe5935008,0xee406f10,0xf57ff06f,0xee307f10]
     -- str r1,[r3]; str r2,[r3,#4]; str r1,[r3,#4]
     (store1,store2,store2wrong)=(0xe5831000,0xe5832004,0xe5831004)
     -- mcr p15,0,r0,c7,c14,1 (DCCIMVAC r0); mcr p15,0,r0,c7,c10,1 (DCCMVAC r0); mcr p15,0,r4,c7,c14,1
     (clean,cleanOnly,cleanR4)=(0xee070f3e,0xee070f3a,0xee074f3e)
     (dsb,ret)=(0xf57ff04f,0xe12fff1e)
     body stores operation=prologue++stores++[dsb]++operation++[dsb,ret]
     reference=body[store1,store2][clean]
     variants=
      [("same",reference)
      ,("wrong-value",body[store1,store2wrong][clean])
      ,("swapped",body[store2,store1][clean])
      ,("wrong-operation",body[store1,store2][cleanOnly])
      ,("missing-operation",body[store1,store2][])
      ,("wrong-operand",body[store1,store2][cleanR4])]
     refusals=
      [spec "maintenance-undeclared" Nothing [clean,ret]
      ,spec "ccsidr-undeclared" Nothing [0xee307f10,ret]
      -- mcr p15,2,r4,c0,c0,0 selects 0x9040, which the table does not declare
      ,spec "selector-undeclared"(Just cache)[0xee404f10,0xee307f10,ret]]
     referenceSpec=spec "reference"(Just cache)reference
 observed<-map snd<$>(O.writeBatch(root</>"batch")(referenceSpec:[spec ident(Just cache)code|(ident,code)<-variants]++refusals)>>=O.loadObservedBatch runner)
 let (referenceObserved,rest)=splitAt 1 observed
     (variantObserved,refusalObserved)=splitAt(length variants)rest
     order=O.platformOrder referenceSpec
     expected=
      [O.PlatformDeviceRead(at 0xfffb3088)0x5a5a1234,O.PlatformSystemWrite N.Csselr 1,O.PlatformBarrier N.Isb
      ,O.PlatformDeviceWrite(at 0xfffb3080)0x11,O.PlatformDeviceWrite(at 0xfffb3084)0x22
      ,O.PlatformBarrier N.Dsb,O.PlatformMaintenance N.Dccimvac 0x9000,O.PlatformBarrier N.Dsb]
 [referenceRun]<-pure referenceObserved
 ensure(N.nativeStatus referenceRun==N.Returned && map(O.registerValue referenceRun)[N.R5,N.R7]==[0x5a5a1234,0x201fe01a])("platform reference run: "++show referenceRun)
 ensure(order referenceRun==Just expected)("platform reference order: "++show(order referenceRun))
 forM_(zip variants variantObserved)$ \((ident,_),run)->
  ensure((order run==order referenceRun)==(ident=="same"))(ident++" platform order: "++show(order run))
 ensure(O.WritesDiffer `elem` O.compareKernelCase referenceSpec referenceRun(variantObserved!!4))"compareKernelCase misses a missing maintenance operation"
 forM_(zip refusals refusalObserved)$ \(refused,run)->
  ensure(N.nativeStatus run==N.UnsupportedInstruction)(O.caseId refused++": "++show(N.nativeStatus run))
 let selected=refusalObserved!!2
 ensure(O.registerValue selected N.Pc==0x8004 && O.registerValue selected N.R7==0 && order selected==Just[O.PlatformSystemWrite N.Csselr 0x9040])("undeclared selector: "++show selected)
 ensure(all(\run->O.registerValue run N.Pc==0x8000 && order run==Just[])(take 2 refusalObserved))"undeclared cache words had an effect"
 path<-O.writeCase(root</>"valid")referenceSpec
 (validCode,validReport)<-runCase runner path
 ensure(validCode==0 && get validReport "status"==s "passed")("platform reference case: "++show validReport)
 (schemaTimed,schemaCode,_,_)<-runBounded 15000000(1024*1024)checker["--schemafile","schemas/native-case.schema.json",path]B.empty
 ensure(not schemaTimed && schemaCode==ExitSuccess)"the schema refuses a cache-register case"
 valid<-B.readFile path>>=jsonRead
 let invalid label item=do
      let candidate=takeDirectory path</>(label<.>"json")
      B.writeFile candidate(encodeCanonical item)
      (code,report)<-runCase runner candidate
      ensure(code==1 && get report "status"==s "invalid_case")(label++": "++show report)
     region change=modifyAt "regions" 2 change valid
     cacheField change=set "kernel"(set "cache"(change(get(get valid "kernel")"cache"))(get valid "kernel"))valid
     entry selector=obj[("selector",hexWord selector),("value",hexWord 0)]
 forM_
  [("device-outside",region(set "address"(s "0xfffb5000")))
  ,("device-crossing",region(set "address"(s "0xfffb4ff8")))
  ,("device-unaligned",region(set "address"(s "0xfffb3082")))
  ,("cache-empty",cacheField(set "ccsidr"(arr[])))
  ,("cache-seventeen",cacheField(set "ccsidr"(arr(map entry[0..16]))))
  ,("cache-duplicate",cacheField(set "ccsidr"(arr[entry 1,entry 1])))
  ,("cache-unknown-field",cacheField(set "level"(hexWord 0)))
  ,("cache-missing-clidr",cacheField(remove "clidr"))
  ](uncurry invalid)
 (_,_,wire,_)<-loadCase path
 let rows=lines(BC.unpack wire)
     cacheRow row=take 2 row=="p "
     deviceRow row=take 9 row=="fffb3080 "
     edit selected change=unlines[if selected row then change row else row|row<-rows]
     runWire input=do
      (timed,code,out,_)<-runBounded 3000000(8*1024*1024)runner[](BC.pack input)
      result<-jsonRead out
      pure(not timed,code,str(get result "status"))
 ensure(filter cacheRow rows==["p c50878 9200003 0 2 0 700fe01a 1 201fe01a"])("cache-register wire row: "++show rows)
 (_,_,plainWire,_)<-O.writeCase(root</>"plain")(spec "plain" Nothing reference)>>=loadCase
 ensure(not(any cacheRow(lines(BC.unpack plainWire))))"a kernel case without cache registers gained a p row"
 admitted<-runWire(edit(const False)id)
 ensure(admitted==(True,ExitSuccess,"returned"))("the runner refused the cache-register wire: "++show admitted)
 forM_
  [edit deviceRow(\row->"fffb5000"++drop 8 row)
  ,edit deviceRow(\row->"fffb4ff8"++drop 8 row)
  ,edit deviceRow(\row->"fffb3082"++drop 8 row)
  ,edit cacheRow(const "p c50878 9200003 0 0")
  ,edit cacheRow(const "p c50878 9200003 0 2 1 0 1 0")
  ]$ \input->do
   refused<-runWire input
   ensure(refused==(True,ExitFailure 1,"invalid_case"))("the runner admitted a malformed wire: "++show refused++"\n"++input)

kernelStackContextRegressions :: FilePath -> IO ()
kernelStackContextRegressions runner=withTemporary "fuji-kernel-contexts"$ \root->do
 base<-B.readFile "emulation/fixtures/kernel-bank-store.json" >>= jsonRead
 copyFile "emulation/fixtures/kernel-bank-store.bin"(root </>"kernel-bank-store.bin")
 let checked low high=case O.mkStackContext(N.GuestAddress low)(N.GuestAddress high)of Left _->False;Right _->True
 ensure(checked 0x3000 0x3020 && not(any(\(low,high)->checked low high)[(0x3004,0x3020),(0x3000,0x3024),(0x3020,0x3020),(0x3020,0x3000)]))"mkStackContext bounds"
 let hex value=s("0x"++replicate(8-length text)'0'++text) where text=showHex(value::Word32)""
     context low high=obj[("low",hex low),("high",hex high)]
     kernel contexts=obj[("stack_contexts",arr contexts)]
     second=obj[("id",s "second-stack"),("address",hex 0x4000),("size",n 32),("permissions",s "rw"),("initial",obj[("zero",b True)])]
     stackSize size=modifyAt "regions" 3(set "size"(n size))
     stackContext i=context(0x3000+0x20*i)(0x3020+0x20*i)
     manyContexts count=stackSize(fromIntegral(0x20*count))(merge base[("kernel",kernel(map stackContext[0..count-1]))])
     optIn=merge base[("regions",arr(list(get base "regions")++[second])),("kernel",kernel[context 0x3000 0x3020,context 0x4000 0x4020])]
     lowBoundAtSp=stackSize 0x60(merge base[("kernel",kernel[context 0x3020 0x3060])])
     path=root</>"case.json"
     invalid label item=do
      B.writeFile path(encodeCanonical item)
      (code,report)<-runCase runner path
      ensure(code==1 && get report "status"==s "invalid_case")(label++": "++show report)
     withContexts contexts=merge optIn[("kernel",kernel contexts)]
 forM_
  [("empty contexts",merge optIn[("kernel",kernel[])])
  ,("seventeen contexts",manyContexts 17)
  ,("unaligned low bound",withContexts[context 0x3004 0x3020])
  ,("unaligned high bound",withContexts[context 0x3000 0x3024])
  ,("empty interval",withContexts[context 0x3020 0x3020])
  ,("overlapping contexts",withContexts[context 0x3000 0x3020,context 0x3010 0x3020])
  ,("unbacked context",withContexts[context 0x3000 0x3020,context 0x5000 0x5020])
  ,("read-only backing",withContexts[context 0x3000 0x3020,context 0x1008 0x1010])
  ,("initial SP outside every context",withContexts[context 0x4000 0x4020])
  ,("initial SP equals a low bound",lowBoundAtSp)
  ,("unknown context field",withContexts[obj[("low",hex 0x3000),("high",hex 0x3020),("depth",n 1)]])
  ,("context on a user case",set "kernel"(kernel[context 0x3000 0x3020])(merge base[("registers",set "cpsr"(s "0x00000010")(get base "registers"))]))
  ](uncurry invalid)
 (_,_,legacyWire,_)<-loadCase "emulation/fixtures/kernel-bank-store.json"
 ensure(not(any((==["c"]).take 1 . words)(lines(BC.unpack legacyWire))))"a legacy kernel wire gained a context row"
 B.writeFile path(encodeCanonical(manyContexts 16))
 (sixteen,sixteenReport)<-runCase runner path
 ensure(sixteen==0 && get sixteenReport "status"==s "passed")("sixteen-context case: "++show sixteenReport)
 B.writeFile path(encodeCanonical optIn)
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed")("opted-in multi-context case: "++show report)
 (_,_,wire,_)<-loadCase path
 let rows=lines(BC.unpack wire)
     at tag=findIndex((==[tag]).take 1 . words)rows
     withoutContext=unlines(filter((/=["c"]).take 1 . words)rows)
 case (at "k",at "c") of
  (Just profile,Just declared)->do
   ensure(declared==profile+1 && words(rows!!declared)==["c","2","3000","3020","4000","4020"])("context wire row: "++show rows)
   ensure(case drop(declared+1)rows of counts:rest->length(words counts)==3 && all(all(\ch->ch>='0'&&ch<='9'))(words counts) && not(any((==["c"]).take 1 . words)rest); _->False)("context wire placement: "++show rows)
  _->failH("opted-in wire has no c row: "++show rows)
 B.writeFile (root</>"plain.json")(encodeCanonical(merge optIn[("kernel",obj[])]))
 (_,_,plainWire,_)<-loadCase(root</>"plain.json")
 ensure(BC.pack withoutContext==plainWire)"a declared context changed more than its c row"
 let code=O.assemble[0xeb00000e,0xe594e010,0xe12fff1e,0,0,0,0,0,0xe92d4ff0,0xe594d000,0xe594f004,0,0,0,0,0,0xe92d4ff0,0xe594d008,0xe594f00c,0xe8bd8ff0]::B.ByteString
     payload=O.assemble[0x000030dc,0x0000104c,0x00003300,0x00001020,0x000010f0,0x00001000]::B.ByteString
 B.writeFile(root</>"nested-code.bin")code
 B.writeFile(root</>"nested-data.bin")payload
 codeDigest<-sha256 code; dataDigest<-sha256 payload
 let artifact ident file bytes digest=obj[("id",s ident),("path",s file),("size",n(fromIntegral(B.length bytes))),("sha256",s digest)]
     mkR ident address size permissions initial=obj[("id",s ident),("address",hex address),("size",n size),("permissions",s permissions),("initial",initial)]
     slice ident bytes=obj[("artifact",s ident),("offset",n 0),("length",n(fromIntegral(B.length bytes)))]
     frame=hexBytes(O.assemble(([0x4000]++replicate 7 0++[0x1004])::[Word32]))
     nested=obj
      [("schema_version",n 1),("id",s "nested-switch"),("origin",s "synthetic")
      ,("provenance",s "NativeTests.hs: BL on the first declared stack, switch to the second, switch back and LDM resume")
      ,("cpu",get base "cpu")
      ,("artifacts",arr[artifact "nested-code" "nested-code.bin" code codeDigest,artifact "nested-data" "nested-data.bin" payload dataDigest])
      ,("entry",hex 0x1000),("exit",hex 0x10f0)
      ,("registers",obj([("r"++show i,hex 0)|i<-[0..12::Int],i/=4]++[("r4",hex 0x4000),("sp",hex 0x3100),("lr",hex 0x10f0),("cpsr",hex 0x600000d3)]))
      ,("regions",arr[mkR "code" 0x1000(fromIntegral(B.length code))"rx"(slice "nested-code" code),mkR "stack" 0x3000 0x100"rw"(obj[("zero",b True)]),mkR "second-stack" 0x3200 0x100"rw"(obj[("zero",b True)]),mkR "data" 0x4000(fromIntegral(B.length payload))"r"(slice "nested-data" payload),mkR "exit" 0x10f0 4"rx"(obj[("zero",b True)])])
      ,("functions",arr[obj[("address",hex 0x1000),("size",n 0x10)],obj[("address",hex 0x1020),("size",n 0x10)],obj[("address",hex 0x1040),("size",n 0x10)]])
      ,("stubs",arr[])
      ,("limits",obj[("instructions",n 4096),("wall_ms",n 4096)])
      ,("expected",obj[("status",s "returned"),("registers",obj[("r0",hex 0),("r4",hex 0x4000),("sp",hex 0x3100),("lr",hex 0x10f0),("pc",hex 0x10f0)]),("memory",arr[obj[("region",s "stack"),("offset",n 0xdc),("hex",s frame)],obj[("region",s "second-stack"),("offset",n 0xdc),("hex",s frame)]]),("events",arr[])])
      ,("exclusions",arr[s "two-stack nested switch control"])
      ,("kernel",kernel[context 0x3000 0x3100,context 0x3200 0x3300])]
 B.writeFile path(encodeCanonical nested)
 (nestedCode,nestedReport)<-runCase runner path
 ensure(nestedCode==0 && get nestedReport "status"==s "passed")("nested two-stack switch: "++show nestedReport)
 let smoke ident dispatchWords payloadWords functions contexts=do
      let codeBytes=O.assemble(([0xeb000016,0xe594e010,0xe12fff1e]++replicate 5 0++dispatchWords++replicate 6 0++[0xe8bd4ff0,0xe1a0f00e]++replicate 6 0++[0xe92d4ff0,0xea000005]++replicate 6 0++[0xe594d008,0xe594f00c]++replicate 2 0)::[Word32])
          payloadBytes=O.assemble(payloadWords::[Word32])
      B.writeFile(root</>(ident++"-code.bin"))codeBytes
      B.writeFile(root</>(ident++"-data.bin"))payloadBytes
      codeDigest<-sha256 codeBytes; payloadDigest<-sha256 payloadBytes
      let extra=[mkR "second-stack" 0x3200 0x100"rw"(obj[("zero",b True)])|length contexts>1]
          item=obj
           [("schema_version",n 1),("id",s ident),("origin",s "synthetic")
           ,("provenance",s "NativeTests.hs: save-36B, resume stub, tail dispatcher and LDR-pc over declared stacks")
           ,("cpu",get base "cpu")
           ,("artifacts",arr[artifact(ident++"-code")(ident++"-code.bin")codeBytes codeDigest,artifact(ident++"-data")(ident++"-data.bin")payloadBytes payloadDigest])
           ,("entry",hex 0x1000),("exit",hex 0x10f0)
           ,("registers",obj([("r"++show i,hex 0)|i<-[0..12::Int],i/=4]++[("r4",hex 0x4000),("sp",hex 0x3100),("lr",hex 0x10f0),("cpsr",hex 0x600000d3)]))
           ,("regions",arr([mkR "code" 0x1000(fromIntegral(B.length codeBytes))"rx"(slice(ident++"-code")codeBytes),mkR "stack" 0x3000 0x100"rw"(obj[("zero",b True)])]++extra++[mkR "data" 0x4000(fromIntegral(B.length payloadBytes))"r"(slice(ident++"-data")payloadBytes),mkR "exit" 0x10f0 4"rx"(obj[("zero",b True)])]))
           ,("functions",arr[obj[("address",hex address),("size",n size)]|(address,size)<-functions])
           ,("stubs",arr[])
           ,("limits",obj[("instructions",n 4096),("wall_ms",n 4096)])
           ,("expected",obj[("status",s "returned"),("registers",obj[("r0",hex 0),("r4",hex 0x4000),("sp",hex 0x3100),("lr",hex 0x10f0),("pc",hex 0x10f0)]),("memory",arr[obj[("region",s "stack"),("offset",n 0xdc),("hex",s frame)]]),("events",arr[])])
           ,("exclusions",arr[s "save, dispatcher and resume-stub control"])
           ,("kernel",kernel contexts)]
      B.writeFile path(encodeCanonical item)
      (code',report')<-runCase runner path
      ensure(code'==0 && get report' "status"==s "passed")(ident++": "++show report')
 smoke "self-dispatch" [0,0] [0x30dc,0x1040,0x30dc,0x1040,0x10f0] [(0x1000,0x10),(0x1040,0x10),(0x1060,0x10),(0x1080,0x10)] [context 0x3000 0x3100]
 smoke "resume-stub" [0xe594d000,0xe594f004] [0x30dc,0x1040,0x3300,0x1020,0x10f0,0x1000] [(0x1000,0x10),(0x1020,0x10),(0x1040,0x10),(0x1060,0x10),(0x1080,0x10)] [context 0x3000 0x3100,context 0x3200 0x3300]

scriptAdapterRegressions :: IO ()
scriptAdapterRegressions=withTemporary "fuji-script-adapter"$ \root->do
 base<-B.readFile "emulation/fixtures/explicit-stub.json" >>= jsonRead
 copyFile "emulation/fixtures/explicit-stub.bin"(root </> "explicit-stub.bin")
 legacy<-case list(get base "stubs") of [one]->pure one;_->failH "explicit stub fixture must contain one stub"
 let path=root </> "script.json"
     memory selector value offset=obj[(selector,s value),("offset",n offset),("hex",s "00")]
     call=obj[("inputs",set "sp"(s "0x00003020")(get legacy "inputs")),("outputs",get legacy "outputs"),("reads",arr[memory "address" "0x00002004" 0,memory "register" "sp" (-1),memory "indirect_register" "r2" 4]),("writes",arr[])]
     stub calls=obj[("address",get legacy "address"),("calls",arr calls)]
     fixture=set "stubs"(arr[stub[call]])base
     load value=do B.writeFile path(encodeCanonical value);loadCase path
     reject label value=do
      result<-try(load value)
      ensure(case result of Left(_::SomeException)->True;Right _->False)(label++" admitted")
 (_,_,legacyWire,_)<-load base
 (_,_,wire,_)<-load fixture
 ensure(BC.isPrefixOf "FUJI_NATIVE_V1\n" legacyWire && BC.isPrefixOf "FUJI_NATIVE_SCRIPT_V1\n" wire) "wire version selection"
 ensure(BC.isSuffixOf "4000 1\n3 1 3 0\n0 6\n1 9\n13 3020\n0 f\na 2004 0 1 00\nr d ffffffff 1 00\ni 2 4 1 00\n" wire) "script public wire encoding"
 void(load(set "stubs"(arr[stub(replicate 128 call)])base))
 void(load(set "stubs"(arr[stub[set "reads"(arr(replicate 64(memory "register" "r2" 0)))call]])base))
 let fullMemory=memory "address" "0x00002004" 0
     largeMemory=set "hex"(s(replicate(2*sizeBytes)'0'))fullMemory
     contracts rows=set "stubs"(arr[stub[set "reads"(arr rows)call]])base
 void(load(contracts[largeMemory,largeMemory]))
 reject "aggregate contract bytes"(contracts[largeMemory,largeMemory,fullMemory])
 reject "per-entry contract bytes"(contracts[set "hex"(s(replicate(2*sizeBytes+2)'0'))fullMemory])
 void(load(set "stubs"(arr[stub[]])base))
 reject "excess calls"(set "stubs"(arr[stub(replicate 129 call)])base)
 reject "unknown call field"(set "stubs"(arr[stub[set "unexpected"(n 0)call]])base)
 reject "SP output"(set "stubs"(arr[stub[set "outputs"(obj[("sp",s "0x00003020")])call]])base)
 reject "ambiguous memory target"(set "stubs"(arr[stub[set "reads"(arr[set "address"(s "0x00002004")(memory "register" "r2" 0)])call]])base)
 reject "excess memory rows"(set "stubs"(arr[stub[set "reads"(arr(replicate 65(memory "register" "r2" 0)))call]])base)
 reject "offset overflow"(set "stubs"(arr[stub[set "reads"(arr[memory "register" "r2" 2147483648])call]])base)
 reject "mixed forms"(set "stubs"(arr[legacy, set "address"(s "0x00004004")(stub[call])])base)
 let span offset len=obj[("region",s "stack"),("offset",n offset),("length",n len)]
     ignored spans=set "expected"(set "ignored_memory"(arr spans)(get fixture "expected"))fixture
     private=ignored[span 0 8]
 (c,regions,_,_)<-load private
 let result stackByte=obj[("status",get(get c "expected")"status"),("registers",get(get c "expected")"registers"),("events",get(get c "expected")"events"),("memory",arr[obj[("address",get(description r)"address"),("bytes",s(hexBytes(if get(description r)"id"==s "stack" then B.singleton stackByte<>B.drop 1(regionBytes r) else regionBytes r)))]|r<-regions])]
 problems<-checkResult c regions(result 0xff)
 ensure(null problems) "private frame projection changed observable result"
 let outputCase=set "expected"(set "memory"(arr[obj[("region",s "data"),("offset",n 0),("hex",s "01000000")]])(get c "expected"))c
     outputResult bytes=set "memory"(arr[if get item "address"==s "0x00002004" then set "bytes"(s bytes)item else item|item<-list(get(result 0xff)"memory")])(result 0xff)
 outputProblems<-checkResult outputCase regions(outputResult "01000000")
 ensure(null outputProblems) "private projection rejected declared pointed output"
 wrongOutputProblems<-checkResult outputCase regions(outputResult "02000000")
 ensure(not(null wrongOutputProblems)) "private projection hid incorrect pointed final output"
 wrongScalarProblems<-checkResult outputCase regions(set "registers"(set "r0"(s "0x00000012")(get(outputResult "01000000")"registers"))(outputResult "01000000"))
 ensure(not(null wrongScalarProblems)) "private projection hid incorrect scalar final output"
 reject "overlapping ignored frames"(ignored[span 0 8,span 4 8])
 reject "frame above entry SP"(ignored[span 24 9])
 reject "ignored caller output"
   (set "expected"
     (set "memory" (arr [obj [("region",s "stack"),("offset",n 0),("hex",s "ff")]]) (get private "expected"))
     private)
 (_,ordinaryRegions,_,_)<-load fixture
 ordinaryProblems<-checkResult fixture ordinaryRegions(result 0xff)
 ensure(not(null ordinaryProblems)) "ordinary memory comparison ignored private bytes"

boundedKernelMemoryAdmission :: FilePath -> FilePath -> IO ()
boundedKernelMemoryAdmission runner checker=withTemporary "fuji-kernel-memory-admission"$ \root->do
 let spec=O.CaseSpec
      { O.caseId="held-memory"
      , O.caseProvenance="NativeTests.hs: synthetic store followed by an unconditional held loop"
      , O.caseExclusion="Kernel instruction-stop admission only; no return ABI or device progress"
      , O.caseEntry=N.GuestAddress 0x8000
      , O.caseExit=N.GuestAddress 0xa000
      , O.caseRegions=
         [ O.mkRegion(N.RegionId "code")(N.GuestAddress 0x8000)12 O.ReadExecute(O.assemble[0xe3a0005a,0xe5820000,0xeafffffe])
         , O.mkRegion(N.RegionId "state")(N.GuestAddress 0x2000)4 O.ReadWrite(B.replicate 4 0)
         , O.mkRegion(N.RegionId "exit")(N.GuestAddress 0xa000)4 O.ReadExecute(O.assemble[0xe12fff1e])
         , O.mkRegion(N.RegionId "stack")(N.GuestAddress 0xb000)32 O.ReadWrite(B.replicate 32 0)
         ]
      , O.caseFunctions=[(N.GuestAddress 0x8000,12)]
      , O.caseInitial=[(r,if r==N.R2 then 0x2000 else 0)|r<-[N.R0 .. N.R12]]++[(N.Sp,0xb020),(N.Lr,0xa000),(N.Cpsr,0x13)]
      , O.caseExpectedStatus=N.InstructionBudget
      , O.caseExpectedRegisters=[]
      , O.caseExpectedMemory=[(N.RegionId "state",O.word32le 0x5a)]
      , O.caseIgnoredMemory=[]
      , O.caseCp14Identity=Nothing
      , O.caseKernel=Just(O.KernelCase(O.InstructionLimit 64)Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
      }
 path<-O.writeCase(root</>"valid")spec
 let schemaAccepts candidate wanted=do
       (timed,code,_,_)<-runBounded 15000000(1024*1024)checker["--schemafile","schemas/native-case.schema.json",candidate]B.empty
       ensure(not timed && code==(if wanted then ExitSuccess else ExitFailure 1))"bounded kernel schema admission differs"
 schemaAccepts path True
 (fixture,regions,_,_)<-loadCase path
 (code,report)<-runCase runner path
 ensure(code==0 && get report "status"==s "passed" && get(get report "runner")"status"==s "instruction_budget")"held kernel memory effect was not accepted"
 let expected=get fixture "expected"
     rejected name value=do
       let invalidPath=takeDirectory path</>(name<.>"json")
       B.writeFile invalidPath(encodeCanonical value)
       schemaAccepts invalidPath False
       admitted<-try(loadCase invalidPath)::IO(Either SomeException(Value,[Region],B.ByteString,[(String,Value)]))
       ensure(case admitted of Left _->True;Right _->False)(name++" was admitted")
 rejected "returned-empty-registers"(set "expected"(set "status"(s "returned")expected)fixture)
 rejected "nonkernel-budget-empty-registers"(remove "kernel" fixture)
 rejected "kernel-budget-empty-memory"(set "expected"(set "memory"(arr[])expected)fixture)
 rejected "wall-budget-empty-registers"(set "expected"(set "status"(s "wall_budget")expected)fixture)
 let wrongMemory=set "expected"(set "memory"(arr[obj[("region",s "state"),("offset",n 0),("hex",s "59000000")]])expected)fixture
 mismatches<-checkResult wrongMemory regions(get report "runner")
 ensure(not(null mismatches))"held kernel admission ignored its independent memory effect"

main :: IO ()
main=do
 [runner,generator,checker]<-getArgs
 scriptAdapterRegressions
 defaultWireRegression
 boundedKernelMemoryAdmission runner checker
 names<-sort.filter((==".json").takeExtension) <$> listDirectory "emulation/fixtures"
 forM_ names$ \name->do
  let path="emulation/fixtures" </> name
  (code,report)<-runCase runner path
  ensure(code==0 && get report "status"==s "passed")(name++": "++show report)
  fixture<-canonicalizePath path >>= readRegularWith(pure())False caseBytes >>= jsonRead
  let result=get report "runner"
  ensure(num(get result "instructions")<=num(get(get fixture "limits")"instructions"))"instruction bound"
  ensure(length(list(get result "trace"))<=64 && length(list(get result "accesses"))<=64)"trace cap"
  let provenance=list(get result "memory_provenance")
  ensure(length provenance<=4096 && fromIntegral(length provenance)<=num(get result "memory_provenance_total"))"provenance cap"
  when(name=="register-offset-word.json")$do
   ensure(map(\p->(get p "kind",get p "address",get p "size",get p "value"))provenance==
    [(s "write",s "0x00002008",n 4,s "0x0000000012345678"),(s "read",s "0x00002008",n 4,s "0x0000000012345678")])"memory provenance values and ordering"
   ensure(map(\p->get p "pc")provenance==map s["0x00001004","0x00001008"])"memory provenance instruction sites"
  when(name=="arithmetic.json")$ensure(get result "instructions"==s "3")"arithmetic instruction count"
  when(name=="instruction-budget.json")$ensure(get result "instructions"==s "3" && get result "trace"==arr(replicate 3(obj[("pc",s "0x00001004"),("instruction",s "0xeafffffe")])) )"exact budget trace"
  when(name=="wall-budget.json")$ensure(num(get result "elapsed_ns")<1000000000)"wall bound"
  when(name=="kernel-barriers.json")$ensure(map(\p->(get p "kind",get p "barrier"))provenance==[(s "write",Null),(s "barrier",s "dmb"),(s "barrier",s "dsb"),(s "barrier",s "isb")])"barrier markers in execution order"
  when(name=="user-barriers.json")$ensure(map(\p->(get p "kind",get p "barrier"))provenance==[(s "barrier",s "dmb"),(s "barrier",s "dsb"),(s "barrier",s "isb")])"user barrier markers in execution order"
  when(name=="kernel-device-load.json")$ensure(map(\p->(get p "kind",get p "address",get p "value"))provenance==[(s "device_read",s "0xfffb30cc",s "0x0000000000000000")])"device load provenance"
  let vfpWords="vfp-" `isPrefixOf` name && get result "status"==s "returned"
  ensure(get result "vfp"==obj[("enabled_by",s(if "kernel-" `isPrefixOf` name then "case" else "runner")),("touched",b vfpWords)])(name++": vfp provenance")
 dispatchRegressions runner
 functionLimitRegressions runner
 instructionLimitRegressions runner checker
 recordingLimitRegressions runner
 contractLimitRegressions runner
 regionCountRegressions runner checker
 readOnlyRegressions runner
 aliasRegressions runner checker
 coverageRegressions runner checker
 schemaContract
 batched<-fixtureBatch runner checker
 wallStopComparison
 isolationBatch runner checker
 batchFailures runner checker
 batchLimits runner
 ownedBatchApi runner
 kernelOutcomes runner
 provenanceRetention runner
 platformOrderRegressions runner checker
 kernelStackContextRegressions runner
 withTemporary "fuji-native-tests"$ \root->do
  artifacts<-filter((==".bin").takeExtension) <$> listDirectory "emulation/fixtures"
  forM_ artifacts$ \name->copyFile("emulation/fixtures" </> name)(root </> name)
  let generated=root </> "generated"
  (generatorTimeout,generatorCode,_,generatorError)<-runBounded 15000000 8192 generator ["--output",generated] B.empty
  ensure(not generatorTimeout && generatorCode==ExitSuccess)("fixture generator failed: "++BC.unpack generatorError)
  generatedNames<-sort.filter(\name->takeExtension name `elem` [".json",".bin"]) <$> listDirectory generated
  ensure(generatedNames==sort(names++artifacts))"generated fixtures must all be checked in and exercised"
  forM_ (names++artifacts)$ \name->do
   originalBytes<-B.readFile("emulation/fixtures" </> name)
   generatedBytes<-B.readFile(generated </> name)
   if takeExtension name==".json" then do
    old<-jsonRead originalBytes; new<-jsonRead generatedBytes
    ensure(old==new)(name++": generated case semantic drift")
   else ensure(originalBytes==generatedBytes)(name++": generated binary drift")
  original<-B.readFile "emulation/fixtures/arithmetic.json" >>= jsonRead
  let path=root </> "case.json"
      nest key change c=set key(change(get c key))c
      region i=modifyAt "regions" i
      artifact=modifyAt "artifacts" 0
      highCode size=nest "regions"(\v->arr(list v++[obj[("id",s "high"),("address",s "0x7ffffff8"),("size",n size),("permissions",s "rx"),("initial",obj[("zero",b True)])]]))
      mutations=[("version",set "schema_version"(n 3)),("extra",set "unreviewed"(b True)),("unknown origin",set "origin"(s "firmware")),("retired CPU",nest "cpu"(set "model"(s "arm926"))),("Thumb",nest "cpu"(set "mode"(s "thumb"))),("zero instructions",nest "limits"(set "instructions"(n 0))),("zero wall",nest "limits"(set "wall_ms"(n 0))),("boolean length",region 0(set "size"(b True))),("integer zero tag",region 1(set "initial"(obj[("zero",n 1)]))),("overflow",region 2(\v->merge v[("address",s "0xfffffffe"),("size",n 4)])),("overlap",region 2(set "address"(s "0x00001004"))),("RWX",region 0(set "permissions"(s "rwx"))),("misaligned entry",set "entry"(s "0x00001005")),("unbounded function",modifyAt "functions" 0(set "size"(n 16))),("unknown register",nest "registers"(set "sctlr"(s "0x00000000"))),("missing state",nest "registers"(remove "cpsr")),("unsupported flags",nest "registers"(set "cpsr"(s "0x00000030"))),("stack alignment",nest "registers"(set "sp"(s "0x0000301c"))),("stack bounds",nest "registers"(set "sp"(s "0x00004000"))),("wrong hash",artifact(set "sha256"(s(replicate 64 '0')))),("slice overflow",region 0(nest "initial"(set "offset"(n 1)))),("parent escape",artifact(set "path"(s "../arithmetic.bin"))),("empty expectation",nest "expected"(set "registers"(obj[]))),("unexpected write permission",nest "expected"(\v->set "memory"(arr(list(get v "memory")++[obj[("region",s "code"),("offset",n 0),("hex",s "00")]]))v))]
      invalid label item=do
       B.writeFile path(encodeCanonical item)
       (code,report)<-runCase runner path
       ensure(code==1 && get report "status"==s "invalid_case")(label++": "++show report)
  forM_ mutations$ \(label,change)->invalid label(change original)
  invalid "execute-never region"(highCode 8 original)
  invalid "CP14 identity on a user case"(set "cp14_identity"(s "0x00004003")original)
  invalid "noncanonical CP14 identity"(set "cp14_identity"(s "0x4003")$nest "registers"(set "cpsr"(s "0x000000d3"))original)
  forM_["0x00000033","0x00000113","0x00000012","0x0000001b","0x01000013"]$ \cpsr->invalid("privileged CPSR "++cpsr)(nest "registers"(set "cpsr"(s cpsr))original)
  bankStore<-B.readFile "emulation/fixtures/kernel-bank-store.json" >>= jsonRead
  forM_
   [("kernel on a user case",set "kernel"(obj[])original)
   ,("unknown kernel field",nest "kernel"(set "clock"(s "0x00000000"))bankStore)
   ,("FPEXC other than EN",nest "kernel"(set "fpexc"(s "0x80000000") . set "cpacr"(s "0x00f00000"))bankStore)
   ,("FPEXC without CPACR",nest "kernel"(set "fpexc"(s "0x40000000"))bankStore)
   ,("provenance rows at the default",nest "kernel"(set "provenance_rows"(n 4096))bankStore)
   ,("provenance rows above the bound",nest "kernel"(set "provenance_rows"(n 131073))bankStore)
   ,("device region outside a kernel case",remove "kernel"bankStore)
   ,("device region outside the banks",modifyAt "regions" 2(set "address"(s "0xfffb5000"))bankStore)
   ,("device region crossing below the banks",modifyAt "regions" 2(set "address"(s "0xfffb2ffc") . set "size"(n 8))bankStore)
   ,("device region off word alignment",modifyAt "regions" 2(set "address"(s "0xfffb30ce"))bankStore)
   ,("device region not a word multiple",modifyAt "regions" 2(set "size"(n 6))bankStore)
   ,("stop address at the entry",nest "kernel"(set "stop"(s "0x00001004"))bankStore)
   ,("stop address outside executable bytes",nest "kernel"(set "stop"(s "0x00003000"))bankStore)
   ,("expected kernel registers outside a kernel case",nest "expected"(set "kernel"(obj[]))original)
   ](uncurry invalid)
  forM_["{\"schema_version\":1,\"schema_version\":1}","{\"schema_version\":NaN}"]$ \raw->do
   B.writeFile path raw; (_,report)<-runCase runner path; ensure(get report "status"==s "invalid_case")"invalid JSON accepted"
  B.writeFile path(encodeCanonical(set "origin"(s "stock")original))
  (stockCode,stockReport)<-runCase runner path
  ensure(stockCode==0 && get stockReport "status"==s "passed" && get stockReport "origin"==s "stock" && get stockReport "profile"==s "stock-bounded")"stock origin must be admitted and reported as a stock profile"
  -- Python's exact int checks rejected integral decimal/exponent tokens too.
  let replaceToken old new text=case stripPrefix old text of
       Just rest->new++rest
       Nothing->case text of []->[];ch:rest->ch:replaceToken old new rest
  forM_ ["1.0","1e0"]$ \spelling->do
   B.writeFile path(BC.pack(replaceToken "\"schema_version\":1" ("\"schema_version\":"++spelling)(BC.unpack(encodeCanonical original))))
   (code,numericReport)<-runCase runner path
   ensure(code==1 && get numericReport "status"==s "invalid_case")"noninteger JSON token accepted"
  B.writeFile path(encodeCanonical(nest "expected"(nest "registers"(set "r0"(s "0x00000004")))original))
  (wrong,report)<-runCase runner path
  ensure(wrong==1 && get report "status"==s "failed" && get(get report "runner")"status"==s "returned" && get(get(get report "runner")"registers")"r0"==s "0x00000003" && not(null(list(get report "mismatches"))) && not(null(list(get(get report "runner")"trace"))))"wrong independent expectation must fail"
  stub<-B.readFile "emulation/fixtures/explicit-stub.json" >>= jsonRead
  let mismatch=nest "registers"(set "r0"(s "0x00000007"))$set "expected"(obj[("status",s "stub_contract"),("registers",obj[("r0",s "0x00000007")]),("memory",arr[]),("events",arr[])])stub
  B.writeFile path(encodeCanonical mismatch); (stubCode,_)<-runCase runner path; ensure(stubCode==0)"stub mismatch did not trap"
  wall<-B.readFile "emulation/fixtures/wall-budget.json" >>= jsonRead
  B.writeFile path(encodeCanonical wall)
  let fake=root </> "fake-runner"
  BC.writeFile fake "#!/bin/sh\nprintf 'partial output\\n'\nprintf 'partial error\\n' >&2\ntrap '' TERM\nsleep 30\n"
  setFileMode fake 0o700
  (timeoutCode,timed)<-runCase fake path
  ensure(timeoutCode==1 && get timed "status"==s "host_timeout" && "partial output" `isInfixOf` str(get timed "stdout") && "partial error" `isInfixOf` str(get timed "stderr"))"timeout partial diagnostics"
  BC.writeFile fake "#!/bin/sh\nprintf 'malformed engine output\\n'\nprintf 'engine detail\\n' >&2\n"
  (malformed,bad)<-runCase fake path
  ensure(malformed==1 && get bad "status"==s "runner_failure" && "malformed engine output" `isInfixOf` str(get bad "runner_stdout") && "engine detail" `isInfixOf` str(get bad "stderr"))"malformed output diagnostics"
  createNamedPipe(root </> "artifact-pipe")0o600
  invalid "FIFO artifact"(artifact(set "path"(s "artifact-pipe"))original)
 (_,_,wire,_)<-loadCase "emulation/fixtures/arithmetic.json"
 let lines'=lines(BC.unpack wire)
     changed row value=unlines[if i==row then value else line|(i,line)<-zip[0::Int ..]lines']
     replace old new text=case stripPrefix old text of Just rest->new++rest;Nothing->case text of []->[];x:xs->x:replace old new xs
     bad=[changed row value|(row,value)<-[(0,"FUJI_NATIVE_V2"),(1,"cortex-r5f-thumb-le"),(1,"arm926-arm-le"),(2,"1004 1080 0 1000"),(2,"1004 1080 10 0"),(2,"1005 1080 10 1000"),(5,"fffffff8 c 5 "++last(words(lines'!!5))),(5,replace " c 5 " " c 7 "(lines'!!5)),(7,replace "2004" "1004"(lines'!!7)),(7,"7ffffff8 8 5 0000000000000000"),(9,"1004 10")]]++[changed 3(unwords[if i==15 then "30" else v|(i,v)<-zip[0::Int ..](words(lines'!!3))]),BC.unpack wire++"unexpected\n",take(B.length wire `div` 2)(BC.unpack wire)]
 forM_ bad$ \input->do
  (timed,code,out,_)<-runBounded 3000000 (8*1024*1024) runner[](BC.pack input)
  result<-jsonRead out
  ensure(not timed && code==ExitFailure 1 && get result "status"==s "invalid_case")"independent wire rejection failed"
 putStrLn(show(length names)++" hand-derived execution fixtures, 29 JSON rejections, 7 privileged-entry rejections, 14 kernel-case rejections, kernel stack-context declaration boundaries, "++show(length bad)++" independent wire rejections, execute-never boundary, stub/output/deadline checks, contract limit boundaries, high region-count boundaries and schema agreement passed")
 putStrLn(show batched++"-case fixture batch, the wall-stop report comparison, 9 isolation controls, batch failure and framing controls, batch limit boundaries, the owned-case batch API, kernel-case outcomes, declared provenance retention and platform-order controls passed")
