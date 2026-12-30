{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString.Char8 as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.SchedulerLockValue (acquireSites, noAcquireSites)
import Emulation.SchedulerPairCheck
import Emulation.SchedulerPairFamily (Pending (..), ReleaseWitness (..), TimerKind (..), TimerWitness (..), checkPendingFamily)
import qualified Emulation.SchedulerPairFamily as F
import Emulation.SchedulerPairModel (Arguments (..), Memory)
import Emulation.SchedulerPairPlan
import qualified Emulation.SchedulerPairS2 as D
import Replacement.RtosOwnFirst.Regions (Domain (..))
import Replacement.RtosScheduler.Regions (Helper (..))

assert :: String -> Bool -> IO ()
assert label value = unless value (error label)

assertLeft :: String -> Refusal -> Either Refusal () -> IO ()
assertLeft label expected result = case result of
  Left actual | actual==expected -> pure ()
  Left actual -> error (label ++ ": expected " ++ show expected ++ ", got " ++ show actual)
  Right () -> error (label ++ ": expected refusal")

assertRight :: String -> Either Refusal () -> IO ()
assertRight label result = case result of
  Right () -> pure ()
  Left actual -> error (label ++ ": unexpected " ++ show actual)

registers :: [Word32] -> D.Registers
registers values = D.Registers (take 16 (values ++ repeat 0)) 0x13 0 0 0

withStack :: Word32 -> Word32 -> [Word32]
withStack sp r0 = [r0,0,0,0,0,0,0,0,0,0,0,0,0,sp,0,0]

traceOf :: [Word32] -> [Boundary] -> Completion -> CallTrace
traceOf values history completion = CallTrace (registers values) (registers values) completion history Nothing

callOf :: Domain -> Word32 -> Semantic -> [Word32] -> Memory -> Memory -> Word32 -> CallTrace -> [Written] -> Call
callOf domain address semantic arguments before after r0 trace writes =
  Call domain (Address address) semantic (if domain==DomainA then 0 else 1) 0x13 (Arguments arguments)
    before after r0 0x13 writes [] 1 10 (Just trace) 0x9000 1 Nothing [] [] S.empty stockTransitions (fixedDispatchEntries Owned)

applyWrites :: Memory -> [Written] -> Memory
applyWrites = foldl (\memory (Written (Address address) _ value) -> M.insert (Address address) value memory)

flagConfigAddress, flagControlAddress, flagWaitAddress, flagTimerAddress :: Word32
flagConfigAddress = 0x4005d178
flagControlAddress = 0x400624b4
flagWaitAddress = 0x40055fdc
flagTimerAddress = 0x40055a3c

mailboxConfigAddress, mailboxControlAddress :: Word32
mailboxConfigAddress = 0x4005d16c
mailboxControlAddress = 0x40062c34

flagBefore :: Memory
flagBefore = M.fromList
  [ (Address flagConfigAddress, 0)
  , (Address (flagConfigAddress+4), 0)
  , (Address (flagConfigAddress+8), 1)
  , (Address flagControlAddress, 0x9000)
  , (Address (flagControlAddress+4), 0x9000)
  , (Address (flagControlAddress+8), flagConfigAddress)
  , (Address (flagControlAddress+0x0c), 5)
  , (Address 0x9000, flagControlAddress)
  , (Address 0x9004, flagControlAddress)
  , (Address 0x9014, flagWaitAddress)
  , (Address flagWaitAddress, 0)
  , (Address (flagWaitAddress+4), flagControlAddress)
  , (Address (flagWaitAddress+8), 1)
  , (Address (flagWaitAddress+0x0c), 1)
  , (Address (flagWaitAddress+0x10), 0)
  , (Address (flagWaitAddress+0x14), 0)
  ]

flagSetWrites :: [Written]
flagSetWrites =
  [ Written (Address (flagControlAddress+0x0c)) 4 5
  , Written (Address (flagWaitAddress+0x14)) 4 5
  , Written (Address flagWaitAddress) 4 0
  , Written (Address flagControlAddress) 4 flagControlAddress
  , Written (Address (flagControlAddress+4)) 4 flagControlAddress
  ]

flagSetCall :: [Written] -> Word32 -> CallTrace -> Call
flagSetCall writes r0 trace =
  callOf DomainA 0x4813c (FamilySemantic FlagSet) [1,4,0,0] flagBefore (applyWrites flagBefore writes) r0 trace writes

flagSetTrace :: Word32 -> CallTrace
flagSetTrace r0 = traceOf (withStack 0 r0) [] Returned

-- Project-authored synthetic call with a foreign flag clear between Save and Resume.
suspendedFlagSetCall :: Call
suspendedFlagSetCall =
  let patternAddress = flagControlAddress+0x0c
      before = M.fromList
        [ (Address flagConfigAddress,0), (Address (flagConfigAddress+8),1)
        , (Address flagControlAddress,0x9000), (Address (flagControlAddress+4),0x9000)
        , (Address patternAddress,0), (Address 0x9000,flagControlAddress)
        , (Address 0x9004,flagControlAddress), (Address 0x9014,flagWaitAddress)
        , (Address flagWaitAddress,0), (Address (flagWaitAddress+0x0c),4)
        , (Address (flagWaitAddress+0x10),0), (Address (flagWaitAddress+0x14),0)
        , (Address 0x400545a4,0), (Address 0x400545c0,1), (Address 0x400545c4,1)
        ]
      prefix =
        [ Written (Address patternAddress) 4 4
        , Written (Address (flagWaitAddress+0x14)) 4 4
        , Written (Address flagControlAddress) 4 flagControlAddress
        , Written (Address (flagControlAddress+4)) 4 flagControlAddress
        , Written (Address 0x400545c0) 4 0, Written (Address 0x400545c4) 4 0
        ]
      clear = Written (Address patternAddress) 4 0
      savedMemory = applyWrites before prefix
      after = applyWrites savedMemory [clear]
      state pc = registers (take 14 (withStack 0x8080 0)++[0x48140,pc])
      caller = WriteOrigin 0 (Address 0x4813c) (Address 0x8080) 0x13 (Address 0x9200) 0 15
      foreignWriter = caller { writerTask=Address 0x9000,writerInstructions=30 }
      boundary kind pc at memory writes origins =
        Boundary kind (Address pc) at 0 (state pc) memory writes [] Nothing 0x9200 origins [] S.empty
      saved = boundary SaveBoundary 0x43640 20 savedMemory prefix (replicate (length prefix) caller)
      resumed = boundary ResumeBoundary 0x43668 40 after [clear] [foreignWriter]
      returned = boundary ReturnBoundary 0x48140 50 after [] []
      trace = CallTrace (state 0x4813c) (state 0x48140) Returned [saved,resumed,returned] Nothing
  in (callOf DomainA 0x4813c (FamilySemantic FlagSet) [1,4,0,0] before after 0 trace (prefix++[clear]))
    { callTask=0x9200,callKernelContext=0,callTaskStack=Just (TaskStack (Address 0x8000) (Address 0x8100))
    , callWriteOrigins=replicate (length prefix) caller++[foreignWriter] }

flagWaitBefore :: Memory
flagWaitBefore = M.union (M.fromList
  [ (Address flagControlAddress, flagControlAddress)
  , (Address (flagControlAddress+4), flagControlAddress)
  , (Address (flagControlAddress+0x0c), 0)
  , (Address (flagTimerAddress+4), 0x44318)
  , (Address (flagTimerAddress+8), 0x9000)
  , (Address 0x8000, 10)
  , (Address 0x8100, 0xdead)
  ]) flagBefore

flagWaitWrites :: Word32 -> [Written]
flagWaitWrites timer =
  [ Written (Address flagControlAddress) 4 0x9000
  , Written (Address (flagControlAddress+4)) 4 0x9000
  , Written (Address 0x9000) 4 flagControlAddress
  , Written (Address 0x9004) 4 flagControlAddress
  , Written (Address 0x9014) 4 flagWaitAddress
  , Written (Address (flagWaitAddress+0x0c)) 4 1
  , Written (Address (flagWaitAddress+0x10)) 4 0
  , Written (Address flagWaitAddress) 4 timer
  , Written (Address (flagWaitAddress+4)) 4 flagControlAddress
  , Written (Address (flagWaitAddress+8)) 4 1
  , Written (Address (flagTimerAddress+4)) 4 0x44318
  , Written (Address (flagTimerAddress+8)) 4 0x9000
  , Written (Address 0x8100) 4 1
  ]

timerBoundary :: BoundaryKind -> Word32 -> Word32 -> Boundary
timerBoundary kind entry task =
  Boundary kind (Address (if kind==TimerInsertBoundary then 0x44c60 else 0x44ca8)) 1 0
    (registers [1,entry]) (M.singleton (Address (entry+8)) task) [] [] (Just entry) task [] [] S.empty

tickBoundary :: Word32 -> Boundary
tickBoundary entry = Boundary TimerConsumeBoundary (Address 0x44d8c) 2 0 (registers [entry]) M.empty [] [] (Just entry) 0x9000 [] [] S.empty

flagWaitCall :: [Written] -> Word32 -> [Boundary] -> Call
flagWaitCall writes r0 history =
  callOf DomainA 0x48b30 (FamilySemantic FlagTimedWait) [1,1,0,0x8100] flagWaitBefore (applyWrites flagWaitBefore writes) r0 (traceOf (withStack 0x8000 r0) history Returned) writes

helperBlockTimedCall :: Word32 -> Maybe Word32 -> Call
helperBlockTimedCall timeout armed =
  let before = M.fromList [(Address 0x8000,timeout),(Address flagWaitAddress,0xdead)
        ,(Address (flagWaitAddress+4),0),(Address (flagTimerAddress+8),0),(Address 0x9014,0)]
      timerWrites = case armed of
        Nothing -> [Written (Address flagWaitAddress) 4 0]
        Just timer -> [Written (Address flagWaitAddress) 4 timer,Written (Address (timer+8)) 4 0x9000]
      writes = timerWrites ++ [Written (Address (flagWaitAddress+4)) 4 flagControlAddress
        ,Written (Address 0x9014) 4 flagWaitAddress]
      history = [timerBoundary TimerInsertBoundary timer 0x9000 | Just timer <- [armed]]
  in callOf DomainA 0x448e4 (FamilySemantic HelperBlockTimed) [1,flagControlAddress,flagWaitAddress,flagTimerAddress]
      before (applyWrites before writes) 0 (traceOf (withStack 0x8000 0) history Returned) writes

flagDeleteWrites :: [Written]
flagDeleteWrites =
  [ Written (Address flagConfigAddress) 4 0
  , Written (Address (flagConfigAddress+4)) 4 0
  , Written (Address (flagConfigAddress+8)) 4 0
  , Written (Address flagControlAddress) 4 flagControlAddress
  , Written (Address (flagControlAddress+4)) 4 flagControlAddress
  , Written (Address (flagControlAddress+0x0c)) 4 0
  , Written (Address flagWaitAddress) 4 0xffffffcf
  ]

flagDeleteCall :: [Written] -> Call
flagDeleteCall writes =
  callOf DomainA 0x4d434 (FamilySemantic FlagDelete) [1] flagBefore (applyWrites flagBefore writes) 0 (flagSetTrace 0) writes

flagDeleteTimerBefore :: Memory
flagDeleteTimerBefore = M.insert (Address (flagTimerAddress+8)) 0x9000 (M.insert (Address (flagTimerAddress+4)) 0x44318 (M.insert (Address flagWaitAddress) flagTimerAddress flagBefore))

flagDeleteTimerCall :: [Written] -> [Boundary] -> Call
flagDeleteTimerCall writes history =
  callOf DomainA 0x4d434 (FamilySemantic FlagDelete) [1] flagDeleteTimerBefore (applyWrites flagDeleteTimerBefore writes) 0 (traceOf (withStack 0 0) history Returned) writes

mailboxBefore :: Memory
mailboxBefore = M.fromList
  [ (Address mailboxConfigAddress, 2)
  , (Address (mailboxConfigAddress+4), 32)
  , (Address (mailboxConfigAddress+8), 1)
  , (Address mailboxControlAddress, mailboxControlAddress)
  , (Address (mailboxControlAddress+4), mailboxControlAddress)
  , (Address (mailboxControlAddress+0x0c), 0x9100)
  , (Address (mailboxControlAddress+0x10), 0x9200)
  , (Address 0x9100, 0x9200)
  , (Address 0x9104, 2)
  , (Address 0x9200, 0)
  , (Address 0x9204, 5)
  , (Address 0x9300, 0)
  , (Address 0x9304, 5)
  ]

mailboxSendCall :: [Written] -> Call
mailboxSendCall writes =
  callOf DomainA 0x4aa44 (FamilySemantic MailboxSend) [1,0x9300] mailboxBefore (applyWrites mailboxBefore writes) 0 (flagSetTrace 0) writes

mailboxDeleteWrites :: [Written]
mailboxDeleteWrites =
  [ Written (Address mailboxConfigAddress) 4 2
  , Written (Address (mailboxConfigAddress+4)) 4 32
  , Written (Address (mailboxConfigAddress+8)) 4 0
  , Written (Address mailboxControlAddress) 4 mailboxControlAddress
  , Written (Address (mailboxControlAddress+4)) 4 mailboxControlAddress
  , Written (Address (mailboxControlAddress+0x0c)) 4 0
  , Written (Address (mailboxControlAddress+0x10)) 4 0
  ]

mailboxDeleteCall :: [Written] -> Call
mailboxDeleteCall writes =
  callOf DomainA 0x4d654 (FamilySemantic MailboxDelete) [1] mailboxBefore (applyWrites mailboxBefore writes) 0 (flagSetTrace 0) writes

misassociated :: Boundary
misassociated = Boundary ResumeBoundary (Address 0x43640) 1 0 (registers (withStack 0x8000 0)) M.empty [] [] Nothing 0x9999 [] [] S.empty

familyCatalogJson :: B.ByteString
familyCatalogJson = B.pack "{\"fill_word\":\"0xe7f000f0\",\"domains\":{\"a\":{\"regions\":[{\"start\":\"0x4813c\",\"end\":\"0x4839c\",\"entries\":[{\"entry\":\"0x4813c\",\"semantic\":{\"kind\":\"family\",\"name\":\"family-flag-set\"}}]}]},\"b\":{\"regions\":[{\"start\":\"0xd80fc\",\"end\":\"0xd835c\",\"entries\":[{\"entry\":\"0xd80fc\",\"semantic\":{\"kind\":\"family\",\"name\":\"family-flag-set\"}}]}]}}}"

loaders :: M.Map Domain B.ByteString
loaders = M.fromList [(DomainA,B.replicate 0xdae0 'x'),(DomainB,B.replicate 0xdaa0 'x')]

familyOnly :: Catalog
familyOnly = Catalog 0xe7f000f0 [Entry DomainA (FamilySemantic FlagSet) (Address 0x4813c)] [Window DomainA (Address 0x4813c) (Address 0x4839c)] []

schedulerEntries :: [Entry]
schedulerEntries = [Entry DomainA (HelperSemantic Notify) (Address 0x44018),Entry DomainB (HelperSemantic Notify) (Address 0xd3fd4)]

unguardedFamily :: Catalog
unguardedFamily = Catalog 0xe7f000f0 (schedulerEntries ++ [Entry DomainA (FamilySemantic FlagSet) (Address 0x4813c)])
  [Window DomainA (Address 0x44018) (Address 0x44044),Window DomainB (Address 0xd3fd4) (Address 0xd4004)] []

guardedFamily :: Catalog
guardedFamily = unguardedFamily { catalogWindows = catalogWindows unguardedFamily ++ [Window DomainA (Address 0x4813c) (Address 0x4839c)] }

schedulerOnly :: Catalog
schedulerOnly = Catalog 0xe7f000f0 schedulerEntries
  [Window DomainA (Address 0x44018) (Address 0x44044),Window DomainB (Address 0xd3fd4) (Address 0xd4004)] []

isLeft :: Either a b -> Bool
isLeft result = case result of Left _ -> True; Right _ -> False

main :: IO ()
main = do
  let retained = suspendedFlagSetCall
  assertRight "synthetic flag setter permits foreign clear while suspended" (checkCall retained)
  retainedTrace <- maybe (error "synthetic flag setter has no trace") pure (callTrace retained)
  let changeHistory f call = call { callTrace = fmap (\trace -> trace { traceHistory = map f (traceHistory trace) }) (callTrace call) }
      changeSave f = changeHistory (\boundary -> if boundaryKind boundary==SaveBoundary then f boundary else boundary) retained
      invalidSaves =
        [ ("ordinary return", changeSave (\boundary -> boundary { boundaryKind=ReturnBoundary }))
        , ("wrong task", changeSave (\boundary -> boundary { boundaryTask=0x9000 }))
        , ("wrong core", changeSave (\boundary -> boundary { boundaryCore=1 }))
        , ("same-task IRQ", changeSave (\boundary -> boundary
            { boundaryRegisters=(boundaryRegisters boundary) { D.processorState=0x92 } }))
        , ("save after resume", changeSave (\boundary -> boundary { boundaryInstructions=45 }))
        , ("wrong save entry", changeSave (\boundary -> boundary { boundaryAddress=Address 0x43644 }))
        , ("missing resume", changeHistory (\boundary -> if boundaryKind boundary==ResumeBoundary then boundary { boundaryKind=ReturnBoundary } else boundary) retained)
        , ("missing prefix", changeSave (\boundary -> boundary { boundaryWrites=[] }))
        , ("unreadable save", changeSave (\boundary -> boundary { boundaryMemory=M.empty }))
        , ("unexplained final effect", retained { callAfter=M.insert (Address (flagControlAddress+0x0c)) 1 (callAfter retained) })
        ]
      changeEvent kind f = changeHistory (\boundary -> if boundaryKind boundary==kind then f boundary else boundary) retained
      invalidContinuations =
        [ (label++" "++show kind,changeEvent kind f)
        | kind <- [ResumeBoundary,ReturnBoundary]
        , (label,f) <-
          [ ("same-task IRQ",\boundary -> boundary
              { boundaryRegisters=(boundaryRegisters boundary) { D.processorState=0x92 } })
          , ("wrong context",\boundary -> boundary
              { boundaryMemory=M.insert (Address 0x400545a4) 1 (boundaryMemory boundary) })
          , ("foreign stack",\boundary ->
              let state = boundaryRegisters boundary
                  values = D.registers state
              in boundary { boundaryRegisters=state { D.registers=take 13 values++[0x70000800]++drop 14 values } })
          , ("wrong task",\boundary -> boundary { boundaryTask=0x9000 })
          , ("wrong core",\boundary -> boundary { boundaryCore=1 })
          ]
        ] ++ [("return before resume",changeEvent ReturnBoundary (\boundary -> boundary { boundaryInstructions=30 }))]
  mapM_ (\(label,invalid) -> assert ("flag suspension rejects " ++ label) (isLeft (checkCall invalid))) (invalidSaves++invalidContinuations)
  let retainSetPattern call =
        let rewrite (Written address size value) = Written address size
              (if address==Address (flagControlAddress+0x0c) && value==0 then 4 else value)
            boundaryPattern boundary = boundary
              { boundaryMemory=if boundaryInstructions boundary>=30
                  then M.insert (Address (flagControlAddress+0x0c)) 4 (boundaryMemory boundary)
                  else boundaryMemory boundary
              , boundaryWrites=map rewrite (boundaryWrites boundary) }
        in (changeHistory boundaryPattern call)
          { callAfter=M.insert (Address (flagControlAddress+0x0c)) 4 (callAfter call)
          , callWrites=map rewrite (callWrites call) }
  assertRight "saved endpoint also permits an unchanged final pattern" (checkCall (retainSetPattern retained))
  mapM_ (\(label,invalid) -> assertLeft ("matching final pattern cannot hide "++label)
    FamilyContinuation (checkCall (retainSetPattern invalid))) invalidContinuations
  let unknownContext kind keepCommitted call =
        let unreadable boundary = if boundaryKind boundary==kind then boundary
              { boundaryMemory=if keepCommitted then boundaryMemory boundary else M.delete (Address 0x400545a4) (boundaryMemory boundary)
              , boundaryUnreadable=S.insert (Address 0x400545a4) (boundaryUnreadable boundary) }
              else boundary
        in (changeHistory unreadable call)
          { callUnreadable=S.insert (Address 0x400545a4) (callUnreadable call) }
      stablePattern = retainSetPattern retained
  mapM_ (\kind -> assertLeft ("unreadable ownership cannot hide behind final pattern "++show kind)
    FamilyContinuation (checkCall (unknownContext kind False stablePattern))) [SaveBoundary,ResumeBoundary,ReturnBoundary]
  assertLeft "an unreadable Save cannot borrow a committed context" FamilyContinuation
    (checkCall (unknownContext SaveBoundary True stablePattern))
  let withoutResume = changeHistory (\boundary -> if boundaryKind boundary==ResumeBoundary
        then boundary { boundaryKind=SelectedBoundary } else boundary) stablePattern
  assertLeft "unreadable Save and absent Resume cannot select final memory" FamilyContinuation
    (checkCall (unknownContext SaveBoundary False withoutResume))
  let foreignSave boundary =
        let state = boundaryRegisters boundary
            values = D.registers state
        in boundary
          { boundaryInstructions=boundaryInstructions boundary-1
          , boundaryRegisters=state { D.processorState=0x92, D.registers=take 13 values++[0x70000800]++drop 14 values }
          , boundaryMemory=M.delete (Address 0x400545a4) (boundaryMemory boundary)
          , boundaryUnreadable=S.insert (Address 0x400545a4) (boundaryUnreadable boundary)
          , boundaryWrites=[], boundaryWriteOrigins=[], boundaryBank=[], boundaryBankOrigins=[] }
      interposed = retained
        { callTrace=fmap (\trace -> trace { traceHistory=concatMap
            (\boundary -> if boundaryKind boundary==SaveBoundary then [foreignSave boundary,boundary] else [boundary]) (traceHistory trace) }) (callTrace retained)
        , callUnreadable=S.insert (Address 0x400545a4) (callUnreadable retained) }
  assertRight "known foreign IRQ does not need the caller context word" (checkCall interposed)
  let corrupt = Written (Address (flagControlAddress+0x0c)) 4 1
      callerOrigin = WriteOrigin (callCore retained) (callAddress retained)
        (Address (D.registers (traceBefore retainedTrace) !! 13)) (callCpsr retained)
        (Address (callTask retained)) (callKernelContext retained) 45
      withSuffix origin =
        let changeReturn boundary = if boundaryKind boundary==ReturnBoundary
              then boundary { boundaryMemory=M.insert (Address (flagControlAddress+0x0c)) 1 (boundaryMemory boundary)
                            , boundaryWrites=boundaryWrites boundary++[corrupt]
                            , boundaryWriteOrigins=boundaryWriteOrigins boundary++[origin] }
              else boundary
        in (changeHistory changeReturn retained)
          { callAfter=M.insert (Address (flagControlAddress+0x0c)) 1 (callAfter retained)
          , callWrites=callWrites retained++[corrupt]
          , callWriteOrigins=callWriteOrigins retained++[origin] }
  assertLeft "caller cannot corrupt flag after resume" FamilyLifetime (checkCall (withSuffix callerOrigin))
  let irqOrigin = callerOrigin { writerContext=1, writerCpsr=0x92, writerSp=Address 0x70000800 }
  assertRight "same-task IRQ remains a foreign writer" (checkCall (withSuffix irqOrigin))
  let noWaiterBefore = M.insert (Address 0x400545a4) 0
        (M.insert (Address flagControlAddress) flagControlAddress
        (M.insert (Address (flagControlAddress+4)) flagControlAddress
        (M.insert (Address flagConfigAddress) 4 flagBefore)))
      noWaiter value =
        let after = M.insert (Address (flagControlAddress+0x0c)) value noWaiterBefore
            ordinaryReturn = Boundary ReturnBoundary (Address 0x43640) 20 0 (registers (withStack 0 0)) after [] [] Nothing 0x9000 [] [] S.empty
        in (callOf DomainA 0x4813c (FamilySemantic FlagSet) [1,4,0,0] noWaiterBefore after 0
          (traceOf (withStack 0 0) [ordinaryReturn] Returned) [Written (Address (flagControlAddress+0x0c)) 4 value])
          { callKernelContext=0 }
  assertRight "ordinary return without waiter retains the set pattern" (checkCall (noWaiter 5))
  assertLeft "ordinary return cannot erase an unmatched set pattern" FamilyEffect (checkCall (noWaiter 0))
  mapM_ (\role -> do
    assertRight ("ordinary flag-set effect is checked for " ++ roleName role)
      (checkCallFor role (noWaiter 5))
    assertLeft ("stock binding cannot bypass an erased flag pattern: " ++ roleName role)
      FamilyEffect (checkCallFor role (noWaiter 0))) [Stock,Owned]
  assertLeft "no-Save return still requires readable caller provenance" FamilyContinuation
    (checkCall (unknownContext ReturnBoundary False (noWaiter 5)))
  let unknownResume = Boundary ResumeBoundary (Address 0x43668) 19 0
        (registers (take 15 (withStack 0 0)++[0x43668])) (M.delete (Address 0x400545a4) noWaiterBefore)
        [] [] Nothing 0x9000 [] [] (S.singleton (Address 0x400545a4))
      unknownNoSave = (noWaiter 5)
        { callTrace=fmap (\trace -> trace { traceHistory=unknownResume:traceHistory trace }) (callTrace (noWaiter 5))
        , callUnreadable=S.singleton (Address 0x400545a4) }
  assertLeft "no-Save path cannot skip an unreadable Resume" FamilyContinuation (checkCall unknownNoSave)
  let correctCall = flagSetCall flagSetWrites 0 (flagSetTrace 0)
  mapM_ (\timeout -> assertRight "nonpositive helper timeout leaves timer unarmed"
    (checkFamilyCall (helperBlockTimedCall timeout Nothing) [])) [0,0xffffffff,0xfffffffe,0x80000000]
  mapM_ (\timeout -> assertRight "positive helper timeout arms timer"
    (checkFamilyCall (helperBlockTimedCall timeout (Just flagTimerAddress)) [])) [1,10,0x7fffffff]
  assertLeft "positive helper timeout cannot omit its timer" FamilyEffect
    (checkFamilyCall (helperBlockTimedCall 1 Nothing) [])
  assertLeft "infinite helper timeout cannot arm a timer" FamilyEffect
    (checkFamilyCall (helperBlockTimedCall 0xffffffff (Just flagTimerAddress)) [])
  let missingTimeout = helperBlockTimedCall 0xffffffff Nothing
      uncapturedTimeout = missingTimeout
        { callBefore=M.delete (Address 0x8000) (callBefore missingTimeout)
        , callAfter=M.delete (Address 0x8000) (callAfter missingTimeout) }
  assertLeft "helper timeout must be captured at entry" FamilyEffect
    (checkFamilyCall uncapturedTimeout [])
  mapM_ (\role -> assertLeft ("role cannot bypass an uncaptured helper timeout: " ++ roleName role)
    FamilyEffect (checkCallFor role uncapturedTimeout)) [Stock,Owned]
  assertRight "correct flag set" (checkFamilyCall correctCall [])
  let forgedResult = [Written (Address (flagWaitAddress+0x14)) 4 6
                     ,Written (Address (flagControlAddress+0x0c)) 4 5
                     ,Written (Address flagWaitAddress) 4 0
                     ,Written (Address flagControlAddress) 4 flagControlAddress
                     ,Written (Address (flagControlAddress+4)) 4 flagControlAddress]
  assertLeft "forged matched flag result" FamilyEffect (checkFamilyCall (flagSetCall forgedResult 0 (flagSetTrace 0)) [])
  assertLeft "wrong status" FamilyReturn (checkFamilyCall (flagSetCall flagSetWrites 1 (flagSetTrace 1)) [])
  let missingResult = [Written (Address (flagControlAddress+0x0c)) 4 5
                      ,Written (Address flagWaitAddress) 4 0
                      ,Written (Address flagControlAddress) 4 flagControlAddress
                      ,Written (Address (flagControlAddress+4)) 4 flagControlAddress]
  assertLeft "missing wait result" FamilyEffect (checkFamilyCall (flagSetCall missingResult 0 (flagSetTrace 0)) [])
  let validSend = [Written (Address 0x9300) 4 0,Written (Address 0x9200) 4 0x9300,Written (Address 0x9304) 4 5]
      forgedSend = [Written (Address 0x9300) 4 0x9200,Written (Address 0x9100) 4 0x9300,Written (Address 0x9304) 4 5]
  assertRight "priority send equal order" (checkFamilyCall (mailboxSendCall validSend) [])
  assertLeft "priority send wrong order" FamilyEffect (checkFamilyCall (mailboxSendCall forgedSend) [])
  let waitWrites = flagWaitWrites flagTimerAddress
      expiryWrites = [write | write@(Written (Address address) _ _) <- waitWrites,address/=0x8100]
  assertLeft "orphan timer" FamilyTimer (checkFamilyCall (flagWaitCall waitWrites 0 [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000]) [])
  assertRight "wake removes timer" (checkFamilyCall (flagWaitCall waitWrites 0 [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000,timerBoundary TimerRemoveBoundary flagTimerAddress 0x9000]) [])
  let freshBefore = M.insert (Address (flagTimerAddress+8)) 0 flagWaitBefore
      freshHistory = [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000,timerBoundary TimerRemoveBoundary flagTimerAddress 0x9000]
      freshTimerCall = callOf DomainA 0x48b30 (FamilySemantic FlagTimedWait) [1,1,0,0x8100]
        freshBefore (applyWrites freshBefore waitWrites) 0 (traceOf (withStack 0x8000 0) freshHistory Returned) waitWrites
  assertRight "wake removes freshly initialized timer" (checkFamilyCall freshTimerCall [])
  let wrongOwner = (timerBoundary TimerRemoveBoundary flagTimerAddress 0x9000)
        { boundaryMemory = M.singleton (Address (flagTimerAddress+8)) 0 }
  assertLeft "removal snapshot must name owner" FamilyTimer
    (checkFamilyCall (flagWaitCall waitWrites 0 [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000,wrongOwner]) [])
  assertLeft "expiry without pop" FamilyTimer (checkFamilyCall (flagWaitCall expiryWrites 0xffffffce [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000]) [])
  assertRight "expiry tick pop" (checkFamilyCall (flagWaitCall expiryWrites 0xffffffce [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000,tickBoundary flagTimerAddress]) [])
  let returnBoundary = Boundary ReturnBoundary (Address 0x43640) 20 0 (registers [0]) M.empty [] [] Nothing 0x9000 [] [] S.empty
      expiryCall = flagWaitCall expiryWrites 0xffffffce [timerBoundary TimerInsertBoundary flagTimerAddress 0x9000,returnBoundary]
      consumeWitness armedAt = TimerWitness flagTimerAddress 0x9000 10 armedAt TimerConsumed
  assertRight "consume witness inside arm-to-return" (checkFamilyCall expiryCall [consumeWitness 10])
  assertLeft "consume witness after return" FamilyTimer (checkFamilyCall expiryCall [consumeWitness 21])
  let pendingBefore = M.insert (Address 0x8100) 1 (M.insert (Address 0x8000) 0xffffffff flagWaitBefore)
      definition = 0x7000
      task = 0x9000
      pendingTerminal = applyWrites pendingBefore (flagWaitWrites 0 ++
        [ Written (Address (task+0x0c)) 4 0x32
        , Written (Address (task+0x18)) 4 0x8000
        , Written (Address (task+0x1c)) 4 0x43668
        , Written (Address (task+8)) 4 definition
        , Written (Address (definition+0x10)) 4 0x2000
        , Written (Address (definition+0x14)) 4 0x7000
        , Written (Address 0x8020) 4 0x48b30
        , Written (Address 0x400545c0) 4 1
        , Written (Address 0x400545c4) 4 0
        ])
      pending = Pending (FamilySemantic FlagTimedWait) DomainA [1,1,0,0x8100] pendingBefore (Just pendingTerminal) task 0x8000 0x53 0x48b30 10 (Just 0xd3) (Just 110) (Just 110) 10 0 S.empty
      release owner core call at address value = ReleaseWitness owner core call at (Address address) value
      callerScheduler = release task 0 90 100 0x400545c0 0
      callerObject = release task 0 95 102 0x400545c4 0
      foreignScheduler = release 0x9001 0 95 101 0x400545c0 1
      earlyForeign = release 0x9001 0 95 99 0x400545c0 1
  assert "interleaved same-lock reacquisition" (checkPendingFamily noAcquireSites [callerScheduler,foreignScheduler,callerObject] pending == Right ())
  assert "acquisition before same-lock release" (checkPendingFamily noAcquireSites [callerScheduler,earlyForeign,callerObject] pending == Left F.FamilyLifetime)
  let site = 0xb210d0
      heldBy value = pending { F.pendingTerminal = Just (M.insert (Address 0x400545c0) value pendingTerminal) }
      k9 = acquireSites [site, 0x443b8]
      reacquired core value = checkPendingFamily k9 [callerScheduler, release 0x9001 core 95 101 0x400545c0 value, callerObject] (heldBy value)
  assert "K9's acquire holds the word with its call site" (reacquired 0 site == Right ())
  assert "core 1's acquire stays stock's" (reacquired 1 1 == Right () && reacquired 1 site == Left F.FamilyLifetime)
  assert "no other value is an acquire of K9's" (all ((== Left F.FamilyLifetime) . reacquired 0) [1, site + 4, 0xb210d1])
  assertRight "flag delete releases waiter" (checkFamilyCall (flagDeleteCall flagDeleteWrites) [])
  assertRight "delete removes waiter timer" (checkFamilyCall (flagDeleteTimerCall flagDeleteWrites [timerBoundary TimerRemoveBoundary flagTimerAddress 0x9000]) [])
  assertLeft "delete leaves waiter timer" FamilyTimer (checkFamilyCall (flagDeleteTimerCall flagDeleteWrites []) [])
  let stranded = [Written (Address flagConfigAddress) 4 0
                 ,Written (Address (flagConfigAddress+4)) 4 0
                 ,Written (Address (flagConfigAddress+8)) 4 0
                 ,Written (Address flagControlAddress) 4 0x9000
                 ,Written (Address (flagControlAddress+4)) 4 flagControlAddress
                 ,Written (Address (flagControlAddress+0x0c)) 4 0
                 ,Written (Address flagWaitAddress) 4 0]
  assertLeft "stranded delete waiter" FamilyDestructor (checkFamilyCall (flagDeleteCall stranded) [])
  assertRight "mailbox delete drain" (checkFamilyCall (mailboxDeleteCall mailboxDeleteWrites) [])
  let reversed = mailboxDeleteWrites ++ [Written (Address 0x9100) 4 0,Written (Address 0x9200) 4 0x9100]
  assertLeft "drain order" FamilyDestructor (checkFamilyCall (mailboxDeleteCall reversed) [])
  let misassociatedCall = flagSetCall flagSetWrites 0 (traceOf (withStack 0 0) [misassociated] Returned)
  assertLeft "misassociated resume" FamilyAssociation (checkFamilyCall misassociatedCall [])
  let outside = flagSetWrites ++ [Written (Address 0x12345678) 4 1]
  assertLeft "out-of-window write" FamilyEffect (checkFamilyCall (flagSetCall outside 0 (flagSetTrace 0)) [])
  case parseCatalog familyCatalogJson of
    Left failure -> error ("family catalog parse: " ++ failure)
    Right catalog -> do
      assert "family catalog entry count" (length (catalogEntries catalog)==2)
      assert "family catalog semantic" (case catalogEntries catalog of Entry _ (FamilySemantic FlagSet) _:_ -> True; _ -> False)
  assert "family-only plan refused" (isLeft (derivePlan Owned B.empty [familyOnly] loaders))
  assert "family without guard refused" (isLeft (derivePlan Owned B.empty [unguardedFamily] loaders))
  case derivePlan Owned B.empty [guardedFamily] loaders of
    Left failure -> error ("guarded family plan: " ++ failure)
    Right plan -> do
      let familyProbes' = [probe | probe <- planProbes plan,probeDomain probe==DomainA,probeKind probe `elem` [TimerInsert,TimerRemove,TimerConsume]]
      assert "family timer probe count" (length familyProbes'==5)
      assert "family timer insert address" (any (\probe -> probeAddress probe==Address 0x44c60 && probeKind probe==TimerInsert) familyProbes')
      assert "family timer remove address" (any (\probe -> probeAddress probe==Address 0x44ca8 && probeKind probe==TimerRemove) familyProbes')
      assert "family timer consume address" (any (\probe -> probeAddress probe==Address 0x44318 && probeKind probe==TimerConsume && probeRegister probe==Register 0) familyProbes')
  case derivePlan Owned B.empty [schedulerOnly] loaders of
    Left failure -> error ("scheduler-only plan: " ++ failure)
    Right plan -> assert "scheduler plan has no family probes" (null [probe | probe <- planProbes plan,probeKind probe `elem` [TimerInsert,TimerRemove,TimerConsume]])
