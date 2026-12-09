{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value (..), eitherDecode, encode, object, toJSON, (.=))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString.Lazy as L
import Data.List (find)
import Emulation.InterfaceJudge
import Emulation.InterfaceStream
  ( AllowanceBasis (..)
  , CausalViolation (..)
  , ChannelDifference (..)
  , ChannelName (..)
  , ChannelTolerance (..)
  , Occurrence (..)
  )
import Emulation.Judge
import System.Environment (getArgs)

main :: IO ()
main = do
  let firmware = Just (Firmware "stock.bin" stockDigest)

  -- Without channel declarations the stream is one ordered channel.
  let legacyStock = runValues stockDigest 16 32 12 ["message", "reply"]
      legacyOwned = runValues ownedDigest 64 96 9 ["message", "reply"]
      legacyWrong = runValues wrongDigest 64 96 8 ["message", "wrong-reply"]
      legacy = report legacyStock legacyOwned [control "wrong-reply" legacyWrong] Null
  equal <- status firmware legacy VerdictEqual
  check (verdictOwned equal == Just ownedDigest && verdictFirmware equal == Just stockDigest)
  check (null (verdictUnmet equal) && null (verdictSurvivors equal))
  check (verdictChannelDifference equal == Nothing && verdictCausalViolation equal == Nothing)
  different <- status firmware (report legacyStock (runValues ownedDigest 64 96 9 ["message", "wrong-reply"]) [control "wrong-reply" legacyWrong] Null) VerdictDifferent
  check (verdictChannelDifference different == Just (ChannelDifference (ChannelName "stream") (Occurrence 1) (Just "reply") (Just "wrong-reply")))
  _ <- status firmware (report legacyStock (runValues ownedDigest 64 96 9 ["message", "reply", "extra"]) [control "wrong-reply" legacyWrong] Null) VerdictDifferent
  let settled = object ["name" .= ("settled" :: String), "observation" .= (2 :: Int)]
      settledWrong = control "wrong-reply" (runValues wrongDigest 64 96 8 ["message", "wrong-reply", at "settled"])
  legacyMilestone <- status firmware (report (runValues stockDigest 16 32 12 ["message", "reply", at "settled"])
    (runValues ownedDigest 64 96 9 ["message", "reply", at "settled"]) [settledWrong] settled) VerdictEqualUpToMilestone
  check (verdictMilestone legacyMilestone == Just (Milestone "settled" (ObservationIndex 2)))
  -- The one channel is ordered, so it allows no tail at the milestone.
  _ <- status firmware (report (runValues stockDigest 16 32 12 ["message", "reply", at "settled"])
    (runValues ownedDigest 64 96 9 ["message", "reply", "extra", at "settled"]) [settledWrong] settled) VerdictDifferent

  -- The channel declarations the producers use: declaration order is
  -- precedence and the timer channel is time-driven.
  let messages = channel "messages" (object ["kind" .= ("queue-in" :: String)]) False
      replies = channel "replies" (object ["kind" .= ("client-reply" :: String)]) False
      timer = channel "timer" (object ["kind" .= ("tick" :: String)]) True
      channels = [messages, replies, channel "presses" (object ["kind" .= ("half-press" :: String)]) False, timer]
      reportOver declared declaredCausal marker stockEvents ownedEvents controlEvents =
        withChannels declared declaredCausal $
          report (runValues stockDigest 16 32 12 stockEvents)
            (runValues ownedDigest 64 96 9 ownedEvents)
            [control "wrong" (runValues wrongDigest 64 96 8 controlEvents)]
            (maybe Null id marker)
      channelReport = reportOver channels

  -- A cross-channel reordering is equal: each channel carries the same events
  -- in the same order.
  interleaved <- status firmware (channelReport [] Nothing
    [message 1, reply 16, tick 1]
    [reply 16, message 1, tick 1]
    [reply 99, message 1, tick 1]) VerdictEqual
  check (verdictChannelDifference interleaved == Nothing)
  check (verdictCausalViolation interleaved == Nothing)

  -- A reordering within a channel is different, naming that channel's first
  -- differing event.
  (parsedWithin, within) <- judgeWith firmware (channelReport [] Nothing
    [message 1, message 2, reply 16]
    [message 2, message 1, reply 16]
    [message 1, message 2, reply 99]) (Just VerdictDifferent)
  check (fmap differenceChannel (verdictChannelDifference within) == Just (ChannelName "messages"))
  check (fmap differenceOccurrence (verdictChannelDifference within) == Just (Occurrence 0))
  check (fmap differenceChannelStock (verdictChannelDifference within) == Just (Just (message 1)))
  check (fmap differenceChannelOwned (verdictChannelDifference within) == Just (Just (message 2)))
  check (verdictCausalViolation within == Nothing)

  -- A declared causal pair holds when the reply follows the message, and is
  -- different when the reply comes first.
  let pair = causal (object ["kind" .= ("queue-in" :: String)]) (object ["kind" .= ("client-reply" :: String)])
  _ <- status firmware (channelReport [pair] Nothing
    [message 1, reply 16] [message 1, reply 16] [message 2, reply 16]) VerdictEqual
  (parsedCausal, broken) <- judgeWith firmware (channelReport [pair] Nothing
    [message 1, reply 16] [reply 16, message 1] [message 2, reply 16]) (Just VerdictDifferent)
  check (fmap violationObservation (verdictCausalViolation broken) == Just 0)
  check (maybe False (("owned" `isInfix`) . violationReason) (verdictCausalViolation broken))
  check (verdictChannelDifference broken == Nothing)
  (parsedBoth, both) <- judgeWith firmware (channelReport [pair] Nothing
    [message 1, reply 16] [reply 17, message 2] [message 2, reply 16]) (Just VerdictDifferent)
  check (verdictChannelDifference both == Just (ChannelDifference
    (ChannelName "messages") (Occurrence 0) (Just (message 1)) (Just (message 2))))
  check (fmap violationObservation (verdictCausalViolation both) == Just 0)
  let bothDocument = objectOf (interfaceVerdictJson parsedBoth both)
      evaluated = object ["status" .= ("evaluated" :: String)]
  check (KM.lookup "channel_evaluation" bothDocument == Just evaluated)
  check (KM.lookup "causal_evaluation" bothDocument == Just evaluated)
  check (case (KM.lookup "channel_difference" bothDocument, KM.lookup "causal_violation" bothDocument) of
    (Just (Object channelRow), Just (Object causalRow)) ->
      KM.lookup "channel" channelRow == Just (String "messages")
        && KM.lookup "observation" causalRow == Just (Number 0)
    _ -> False)
  let uncaused = causal (object ["kind" .= ("absent" :: String)]) (object ["kind" .= ("client-reply" :: String)])
  missingCause <- status firmware (channelReport [uncaused] Nothing
    [message 1, reply 16] [message 1, reply 16] [message 2, reply 16]) VerdictDifferent
  check (maybe False (("stock's observation 1 matches no earlier" `isInfix`) . violationReason) (verdictCausalViolation missingCause))

  -- Causal pairs are counted: a second reply whose message has not arrived
  -- yet is different even though an earlier message exists, while each reply
  -- following its own message holds.
  _ <- status firmware (channelReport [pair] Nothing
    [message 1, reply 16, message 2, reply 17]
    [message 1, message 2, reply 16, reply 17]
    [message 2, reply 16, message 2, reply 17]) VerdictEqual
  secondReply <- status firmware (channelReport [pair] Nothing
    [message 1, reply 16, message 2, reply 17]
    [message 1, reply 16, reply 17, message 2]
    [message 2, reply 16, message 2, reply 17]) VerdictDifferent
  check (fmap violationObservation (verdictCausalViolation secondReply) == Just 2)
  check (verdictChannelDifference secondReply == Nothing)

  -- A control that only reorders channels is a survivor; one that breaks a
  -- declared pair is detected.
  survived <- status firmware (channelReport [] Nothing
    [message 1, reply 16, tick 1] [message 1, reply 16, tick 1] [reply 16, message 1, tick 1]) VerdictNoVerdict
  check (verdictSurvivors survived == ["wrong"])
  _ <- status firmware (channelReport [pair] Nothing
    [message 1, reply 16, tick 1] [message 1, reply 16, tick 1] [reply 16, message 1, tick 1]) VerdictEqual

  -- An already broken stock pair must not qualify an identical wrong role.
  -- Positive reporting still names the stock-side causal finding.
  let uncausedEvents = [reply 16, message 1]
  identicalUncaused <- status firmware (channelReport [pair] Nothing
    uncausedEvents uncausedEvents uncausedEvents) VerdictNoVerdict
  check (verdictSurvivors identicalUncaused == ["wrong"])
  check (maybe False (("stock" `isInfix`) . violationReason) (verdictCausalViolation identicalUncaused))
  check (not (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
    (verdictConditions identicalUncaused)))
  let absentMarker = object ["name" .= ("settled" :: String), "observation" .= (2 :: Int)]
  identicalMissingMarker <- status firmware (channelReport [] (Just absentMarker)
    [message 1, reply 16] [message 1, reply 16] [message 1, reply 16]) VerdictNoVerdict
  check (verdictSurvivors identicalMissingMarker == ["wrong"])
  check (not (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
    (verdictConditions identicalMissingMarker)))

  -- A route resumed from a checkpoint is compared from its start marker:
  -- with the milestone at the run's end, an extra owned event on an ordered
  -- channel is different.
  let bound = object ["name" .= ("instruction-bound" :: String), "observation" .= (4 :: Int)]
      start = object ["name" .= ("post-boot" :: String), "observation" .= (0 :: Int)]
  resumed <- status firmware (channelReport [] (Just bound)
    [at "post-boot", message 1, press 1, tick 1, at "instruction-bound"]
    [at "post-boot", message 1, press 1, press 2, tick 1, at "instruction-bound"]
    [at "post-boot", message 2, press 1, tick 1, at "instruction-bound"]) VerdictDifferent
  check (verdictChannelDifference resumed == Just (ChannelDifference (ChannelName "presses") (Occurrence 1) Nothing (Just (press 2))))
  -- A start marker is not a milestone: declaring one leaves the report
  -- unable to judge the events after it.
  startDeclared <- status firmware (channelReport [] (Just start)
    [at "post-boot", message 1, press 1, tick 1]
    [at "post-boot", message 1, press 1, press 2, tick 1]
    [at "post-boot", message 2, press 1, tick 1]) VerdictNoVerdict
  check (any ("follows its milestone marker" `isInfix`) (verdictReasons startDeclared))
  _ <- status firmware (channelReport [] (Just start)
    [at "post-boot", message 1, press 1]
    [at "post-boot", message 1, press 1]
    [at "post-boot", message 2, press 1]) VerdictNoVerdict

  -- At an end milestone an ordered channel may carry a declared tail: within
  -- the allowance on either side it is equal up to the milestone, beyond it
  -- or with a different event it is different.
  let presses = channelWithin "presses" (object ["kind" .= ("half-press" :: String)]) False 1 "a press can land after the bound"
      allowed = reportOver [messages, replies, presses, timer]
      phaseAt :: Int -> Value
      phaseAt index = object ["name" .= ("phase" :: String), "observation" .= index]
  (parsedTail, withinTail) <- judgeWith firmware (allowed [] (Just (phaseAt 2))
    [message 1, press 1, at "phase"]
    [message 1, press 1, press 2, at "phase"]
    [message 2, press 1, at "phase"]) (Just VerdictEqualUpToMilestone)
  check (verdictChannelDifference withinTail == Nothing)
  check (toleranceOf "presses" withinTail == Just (ChannelTolerance (ChannelName "presses") False 1
    (DeclaredAllowance "a press can land after the bound") 1 2))
  check (toleranceOf "messages" withinTail == Just (ChannelTolerance (ChannelName "messages") False 0 OrderedDefault 1 1))
  check (toleranceOf "timer" withinTail == Just (ChannelTolerance (ChannelName "timer") True 1 TimeDrivenDefault 0 0))
  _ <- status firmware (allowed [] (Just (phaseAt 3))
    [message 1, press 1, press 2, at "phase"]
    [message 1, press 1, at "phase"]
    [message 2, press 1, at "phase"]) VerdictEqualUpToMilestone
  beyondTail <- status firmware (allowed [] (Just (phaseAt 2))
    [message 1, press 1, at "phase"]
    [message 1, press 1, press 2, press 3, at "phase"]
    [message 2, press 1, at "phase"]) VerdictDifferent
  check (verdictChannelDifference beyondTail == Just (ChannelDifference (ChannelName "presses") (Occurrence 2) Nothing (Just (press 3))))
  _ <- status firmware (allowed [] (Just (phaseAt 3))
    [message 1, press 1, press 2, at "phase"]
    [message 1, press 1, press 3, at "phase"]
    [message 2, press 1, at "phase"]) VerdictDifferent
  -- Without a declared allowance the ordered tail is different.
  _ <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, press 1, at "phase"]
    [message 1, press 1, press 2, at "phase"]
    [message 2, press 1, at "phase"]) VerdictDifferent
  beforeMilestone <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, press 1, at "phase"]
    [message 1, press 2, at "phase"]
    [message 2, press 1, at "phase"]) VerdictDifferent
  check (fmap differenceChannel (verdictChannelDifference beforeMilestone) == Just (ChannelName "presses"))
  check (fmap differenceOccurrence (verdictChannelDifference beforeMilestone) == Just (Occurrence 0))

  -- A time-driven channel's allowance defaults to one occurrence on either
  -- side.
  milestoneTimer <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, tick 1, at "phase"]
    [message 1, tick 1, tick 2, at "phase"]
    [message 2, tick 1, at "phase"]) VerdictEqualUpToMilestone
  check (verdictMilestone milestoneTimer == Just (Milestone "phase" (ObservationIndex 2)))
  check (verdictChannelDifference milestoneTimer == Nothing)
  check (toleranceOf "timer" milestoneTimer == Just (ChannelTolerance (ChannelName "timer") True 1 TimeDrivenDefault 1 2))
  _ <- status firmware (channelReport [] (Just (phaseAt 3))
    [message 1, tick 1, tick 2, at "phase"]
    [message 1, tick 1, at "phase"]
    [message 2, tick 1, at "phase"]) VerdictEqualUpToMilestone
  _ <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, tick 1, at "phase"]
    [message 1, tick 1, tick 2, tick 3, at "phase"]
    [message 2, tick 1, at "phase"]) VerdictDifferent
  _ <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, tick 1, at "phase"]
    [message 1, tick 2, at "phase"]
    [message 2, tick 1, at "phase"]) VerdictDifferent
  -- An empty side does not satisfy a time-driven channel when the other side
  -- carries more than the allowance.
  emptyTimer <- status firmware (channelReport [] (Just (phaseAt 3))
    [message 1, tick 1, tick 2, at "phase"]
    [message 1, at "phase"]
    [message 2, tick 1, tick 2, at "phase"]) VerdictDifferent
  check (verdictChannelDifference emptyTimer == Just (ChannelDifference (ChannelName "timer") (Occurrence 1) (Just (tick 2)) Nothing))
  -- Without a milestone a time-driven channel must be equal, and no channel
  -- is judged under an allowance.
  _ <- status firmware (channelReport [] Nothing
    [message 1, tick 1] [message 1, tick 1, tick 2] [message 2, tick 1]) VerdictDifferent
  unbounded <- status firmware (channelReport [] Nothing
    [message 1, tick 1, tick 2] [message 1, tick 1] [message 2, tick 1]) VerdictDifferent
  check (toleranceOf "timer" unbounded == Just (ChannelTolerance (ChannelName "timer") True 0 NoMilestone 2 1))
  noMilestone <- status firmware (allowed [] Nothing
    [message 1, press 1] [message 1, press 1, press 2] [message 2, press 1]) VerdictDifferent
  check (fmap toleranceBasis (toleranceOf "presses" noMilestone) == Just NoMilestone)

  -- A milestone a side does not carry is different, never a milestone pass.
  missingOwned <- status firmware (channelReport [] (Just (phaseAt 2))
    [message 1, tick 1, at "phase"]
    [message 1, tick 1]
    [message 2, tick 1, at "phase"]) VerdictDifferent
  check (any ("owned does not reach milestone phase" `isInfix`) (verdictReasons missingOwned))

  -- An event no declared channel claims leaves the declaration unable to
  -- judge the stream.
  unclaimed <- status firmware (channelReport [] Nothing
    [message 1, object ["kind" .= ("unknown" :: String)]]
    [message 1] [message 2]) VerdictNoVerdict
  check (any ("matches no declared channel" `isInfix`) (verdictReasons unclaimed))
  check (case verdictInterfaceEvaluation unclaimed of
    Just (RelationsNotEvaluated reason) -> "matches no declared channel" `isInfix` reason
    _ -> False)

  -- A declaration with no source, an empty selector, an empty name, or a
  -- tail allowance that is negative or gives no reason is refused.
  refused (channelReportWith [withoutSource (channel "messages" (object ["kind" .= ("queue-in" :: String)]) False) ] [] Null)
  refused (channelReportWith [channel "messages" (object []) False ] [] Null)
  refused (channelReportWith [object ["name" .= ("" :: String), "match" .= object ["kind" .= ("queue-in" :: String)], "sources" .= (["test"] :: [String])] ] [] Null)
  refused (channelReportWith [] [object ["first" .= object ["kind" .= ("queue-in" :: String)], "then" .= object ["kind" .= ("client-reply" :: String)]]] Null)
  refused (channelReportWith [channelWithin "messages" (object ["kind" .= ("queue-in" :: String)]) False (-1) "late"] [] Null)
  refused (channelReportWith [channelWithin "messages" (object ["kind" .= ("queue-in" :: String)]) False 1 " "] [] Null)

  -- The verdict document names the differing channel, the violated pair and
  -- each channel's allowance.
  let document = objectOf (interfaceVerdictJson parsedWithin within)
  check (KM.lookup "mode" document == Just (String "interface-stream"))
  check (case KM.lookup "channel_difference" document of
    Just (Object row) -> KM.lookup "channel" row == Just (String "messages")
      && KM.lookup "occurrence" row == Just (Number 0)
    _ -> False)
  let causalDocument = objectOf (interfaceVerdictJson parsedCausal broken)
  check (case KM.lookup "causal_violation" causalDocument of
    Just (Object row) -> KM.member "observation" row && KM.member "first" row
      && KM.member "then" row && KM.member "reason" row
    _ -> False)
  let tailDocument = objectOf (interfaceVerdictJson parsedTail withinTail)
      pressRow = case KM.lookup "channel_tolerances" tailDocument of
        Just (Array rows) -> find (\row -> KM.lookup "channel" (objectOf row) == Just (String "presses")) rows
        _ -> Nothing
  check (fmap objectOf pressRow == Just (KM.fromList
    [ ("channel", String "presses"), ("time_driven", Bool False), ("tail_allowance", Number 1)
    , ("allowance_basis", String "declared"), ("allowance_reason", String "a press can land after the bound")
    , ("stock_events", Number 1), ("owned_events", Number 2), ("tail_used", Number 1) ]))

  -- The execution and digest conditions keep their verdicts.
  let incomplete = object
        [ "image_sha256" .= stockDigest, "complete" .= False
        , "events" .= (["message", "reply"] :: [Value])
        , "fetch_receipts" .= [object ["start" .= (16 :: Int), "end" .= (32 :: Int), "fetches" .= (12 :: Int)]]
        ]
  _ <- status firmware (report incomplete legacyOwned [control "wrong-reply" legacyWrong] Null) VerdictNoVerdict
  _ <- status firmware (report (runValues stockDigest 12 32 12 ["message", "reply"]) legacyOwned [control "wrong-reply" legacyWrong] Null) VerdictNoVerdict
  _ <- status firmware (report (runValues stockDigest 16 32 0 ["message", "reply"]) legacyOwned [control "wrong-reply" legacyWrong] Null) VerdictNoVerdict
  _ <- status firmware (report legacyStock (runValues ownedDigest 64 100 9 ["message", "reply"]) [control "wrong-reply" legacyWrong] Null) VerdictNoVerdict
  _ <- status firmware (report legacyStock legacyOwned [control "wrong-reply" (runValues wrongDigest 64 96 0 ["message", "wrong-reply"])] Null) VerdictNoVerdict
  _ <- status firmware (report legacyStock legacyOwned [] Null) VerdictNoVerdict
  _ <- status firmware (report legacyStock legacyOwned [control "wrong-reply" legacyOwned] Null) VerdictNoVerdict
  _ <- status firmware (without "retired_extents" legacy) VerdictNoVerdict
  _ <- status firmware (without "owned_extents" legacy) VerdictNoVerdict
  missingFirmware <- judge Nothing legacy
  check (verdictStatus missingFirmware == VerdictNotRun)
  otherFirmware <- judge (Just (Firmware "other.bin" wrongDigest)) legacy
  check (verdictStatus otherFirmware == VerdictNoVerdict)
  check (case parseInterfaceReport "{\"mode\":\"interface-stream\",\"schema\":1}" of Left _ -> True; Right _ -> False)
  driverOrderContract firmware

  _ <- status firmware (timingCase 10 2 [] []) VerdictEqualUpToMilestone
  (parsedRate, slow) <- judgeWith firmware (timingCase 5 2 [] []) (Just VerdictDifferent)
  check (maybe False ("serviced ticks 5, independent board-time range 8..12" `isInfix`) (verdictTimingDifference slow))
  check (verdictChannelDifference slow == Nothing && verdictCausalViolation slow == Nothing)
  checkNotEvaluated parsedRate slow "serviced ticks 5"
  _ <- status firmware (timingCase 10 1 [] []) VerdictDifferent
  _ <- status firmware (timingCase 10 2 [2,4,6,8] [2,5,8,10]) VerdictDifferent
  _ <- status firmware (timingCase 10 2 [2,4,6,8] [2,6,8]) VerdictDifferent
  let slowBoth = timingCase 5 2 [] []
      slowStock = timingRun stockDigest 16 (timingEvents 5 2 [] 0)
      noStockProgress = Object (KM.insert "stock" slowStock (objectOf slowBoth))
      missingClock = changeOwned (without "clock") (timingCase 10 2 [] [])
      shorterClock = changeOwned (\run -> Object (KM.insert "clock"
        (object ["origin" .= (0 :: Int), "first_tick" .= (30000 :: Int), "end" .= (150000 :: Int)]) (objectOf run))) (timingCase 5 2 [] [])
  slowStockVerdict <- status firmware noStockProgress VerdictNoVerdict
  check (verdictSurvivors slowStockVerdict == ["wrong-reply"])
  check (not (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
    (verdictConditions slowStockVerdict)))
  (missingParsed, missing) <- judgeWith firmware missingClock (Just VerdictNoVerdict)
  checkNotEvaluated missingParsed missing "missing independent board-clock window"
  check (verdictTimingDifference missing == Nothing)
  (shortParsed, shorter) <- judgeWith firmware shorterClock (Just VerdictNoVerdict)
  checkNotEvaluated shortParsed shorter "board-time spans differ"
  check (verdictTimingDifference shorter == Nothing)

  -- Identical events with complete execution are not a detected wrong role
  -- merely because its required independent evidence is missing or invalid.
  let measured = timingCase 10 2 [] []
      sameEvents = timingEvents 10 2 [] 0
      sameControl = timingRun wrongDigest 64 sameEvents
      withControl run = changeControls [control "wrong-timing" run] measured
      withClock origin first end = changeClock (object
        ["origin" .= (origin :: Int), "first_tick" .= (first :: Int), "end" .= (end :: Int)])
      checkSurvivor run reason = do
        verdict <- status firmware (withControl run) VerdictNoVerdict
        check (verdictSurvivors verdict == ["wrong-timing"])
        check (not (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
          (verdictConditions verdict)))
        check (any (\condition -> conditionName condition == InterfaceExecution && conditionMet condition)
          (verdictConditions verdict))
        check (any (reason `isInfix`) (verdictDiagnostics verdict))
  checkSurvivor (without "clock" sameControl) "missing independent board-clock window"
  checkSurvivor (changeClock Null sameControl) "missing independent board-clock window"
  checkSurvivor (withClock 40000 30000 300000 sameControl) "nonmonotonic board-clock window"
  checkSurvivor (withClock 0 30000 150000 sameControl) "board-time spans differ"
  checkSurvivor (without "clock" (timingRun wrongDigest 64 (filter (/= at "end") sameEvents))) "missing independent board-clock window"
  checkSurvivor (timingRun wrongDigest 64 (drop 1 (timingEvents 5 2 [] 0))) "delay return has no observed call"
  -- A second begin before the earlier return cannot silently replace the
  -- earlier timestamp even though all board ticks are present. This is
  -- insufficient correspondence, not measured wrong-role behavior.
  let overlap = take 2 sameEvents ++ take 1 sameEvents ++ drop 2 sameEvents
      ambiguousControl = timingRun wrongDigest 64 overlap
      ambiguousOwned = changeOwned (const (timingRun ownedDigest 64 overlap)) measured
      ambiguousStock = Object (KM.insert "stock" (timingRun stockDigest 16 overlap) (objectOf measured))
  checkSurvivor ambiguousControl "overlapping duration starts lack occurrence identity"
  (ownedOverlapParsed, ownedOverlap) <- judgeWith firmware ambiguousOwned (Just VerdictNoVerdict)
  checkNotEvaluated ownedOverlapParsed ownedOverlap "overlapping duration starts lack occurrence identity"
  stockOverlap <- status firmware ambiguousStock VerdictNoVerdict
  check (any ("overlapping duration starts lack occurrence identity" `isInfix`) (verdictDiagnostics stockOverlap))
  check (not (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
    (verdictConditions stockOverlap)))
  -- Reuse of the same rule/channel after the earlier end stays admissible.
  let repeated replyValue =
        let first = timingEvents 10 2 [] replyValue
        in take 4 first ++ take 1 first ++ take 1 (drop 3 first) ++ drop 4 first
      repeatedStock = Object (KM.insert "stock" (timingRun stockDigest 16 (repeated 0)) (objectOf measured))
      repeatedBoth = changeOwned (const (timingRun ownedDigest 64 (repeated 0))) repeatedStock
  _ <- status firmware (changeControls [control "wrong-reply" (timingRun wrongDigest 64 (repeated 99))] repeatedBoth) VerdictEqualUpToMilestone
  refused (withControl (changeClock (object ["origin" .= (0 :: Int)]) sameControl))
  same <- status firmware (withControl sameControl) VerdictNoVerdict
  check (verdictSurvivors same == ["wrong-timing"])
  -- Valid independent rate, duration, skew and unreached endpoint are genuine
  -- differences, not missing evidence. Each is the sole discriminating control.
  let detectedRun run = do
        verdict <- status firmware (withControl run) VerdictEqualUpToMilestone
        check (null (verdictSurvivors verdict))
        check (any (\condition -> conditionName condition == DetectedWrongVariant && conditionMet condition)
          (verdictConditions verdict))
  detectedRun (timingRun wrongDigest 64 (timingEvents 5 2 [] 0))
  detectedRun (timingRun wrongDigest 64 (timingEvents 10 1 [] 0))
  detectedRun (withClock 0 90000 300000 sameControl)
  detectedRun (timingRun wrongDigest 64 (filter (/= at "end") sameEvents))
  let wrongCadence = control "wrong-cadence" (timingRun wrongDigest 64 (timingEvents 10 2 [2,5,8,10] 0))
  _ <- status firmware (changeControls [wrongCadence] (timingCase 10 2 [2,4,6,8] [2,4,6,8])) VerdictEqualUpToMilestone
  -- A genuine detected control does not disappear when another executed but
  -- incomparable control survives; the existing at-least-one gate is unchanged.
  mixed <- status firmware (changeControls
    [control "unmeasured" (without "clock" sameControl),
     control "wrong-duration" (timingRun wrongDigest 64 (timingEvents 10 1 [] 0))] measured) VerdictEqualUpToMilestone
  check (verdictSurvivors mixed == ["unmeasured"])
  check (any ("unmeasured" `isInfix`) (verdictDiagnostics mixed))

  putStrLn "independent timing evidence and channel/causal finding controls passed"
  putStrLn "interface stream judge behavioral tests passed"

driverOrderContract :: Maybe Firmware -> IO ()
driverOrderContract firmware = do
  arguments <- getArgs
  path <- case arguments of
    [value] -> pure value
    _ -> fail "expected the production payload declaration"
  declaration <- L.readFile path >>= either fail pure . eitherDecode
  let arrival :: Int -> Value
      arrival operation = object ["kind" .= ("queue-in" :: String), "operation" .= operation, "sender" .= (3 :: Int), "payload" .= ([] :: [Int])]
      copied :: Int -> Int -> Value
      copied address byte = object ["kind" .= ("store" :: String), "address" .= address, "bytes" .= [byte]]
      contract left right =
        Object (KM.insert "payload_projection" declaration (objectOf (report
          (runValues stockDigest 16 32 12 left)
          (runValues ownedDigest 64 96 9 right)
          [control "changed-command" (runValues wrongDigest 64 96 8 [arrival (15106 :: Int)])] Null)))
  mapM_ (\(operation, address) -> do
    let command = arrival operation
        first = copied address (17 :: Int)
        second = copied address 34
    _ <- status firmware (contract [command, first] [command, first]) VerdictEqual
    before <- status firmware (contract [command, first] [first, command]) VerdictDifferent
    check (verdictChannelDifference before == Nothing && verdictCausalViolation before /= Nothing)
    repeated <- status firmware (contract [command, first, command, second] [command, first, second, command]) VerdictDifferent
    check (verdictChannelDifference repeated == Nothing && verdictCausalViolation repeated /= Nothing)
    initial <- status firmware (contract [first, command] [first, command]) VerdictDifferent
    check (verdictCausalViolation initial /= Nothing)
    ) ([(15104, 23711576), (15105, 23711744), (15106, 23711748), (15107, 23711776),
        (15108, 23711800), (15109, 23711824), (15110, 23711836), (15111, 23711900),
        (15115, 23712024), (15117, 23712040), (15127, 23712300), (15141, 23712508)] :: [(Int, Int)])
  let wake = object ["kind" .= ("queue-in" :: String), "operation" .= (15179 :: Int), "sender" .= (47 :: Int), "payload" .= ([] :: [Int])]
      effect = object ["kind" .= ("peer-request" :: String), "queue" .= (44 :: Int), "operation" .= (15372 :: Int), "payload" .= ([] :: [Int])]
      signal = object ["kind" .= ("callback" :: String), "entry" .= (15922860 :: Int)]
  _ <- status firmware (contract [signal, wake, effect] [signal, wake, effect]) VerdictEqual
  broken <- status firmware (contract [signal, wake, effect] [signal, effect, wake]) VerdictDifferent
  check (verdictChannelDifference broken == Nothing && verdictCausalViolation broken /= Nothing)
  counted <- status firmware (contract [signal, wake, effect, signal, wake, effect] [signal, wake, effect, signal, effect, wake]) VerdictDifferent
  check (verdictChannelDifference counted == Nothing && verdictCausalViolation counted /= Nothing)
  _ <- status firmware (contract
    [arrival (15110 :: Int), copied (23711836 :: Int) (17 :: Int), signal, wake, effect]
    [signal, wake, arrival (15110 :: Int), effect, copied (23711836 :: Int) (17 :: Int)]) VerdictEqual
  pure ()

check :: Bool -> IO ()
check yes = unless yes (fail "interface stream verdict differs")

judge :: Maybe Firmware -> Value -> IO Verdict
judge image value = snd <$> judgeWith image value Nothing

judgeWith :: Maybe Firmware -> Value -> Maybe VerdictStatus -> IO (InterfaceReport, Verdict)
judgeWith image value expected = do
  parsed <- either fail pure (parseInterfaceReport (L.toStrict (encode value)))
  let verdict = judgeInterfaceReport image (ReportDigest "report-digest") parsed
  case expected of
    Just wanted -> check (verdictStatus verdict == wanted)
    Nothing -> pure ()
  pure (parsed, verdict)

status :: Maybe Firmware -> Value -> VerdictStatus -> IO Verdict
status image value expected = snd <$> judgeWith image value (Just expected)

refused :: Value -> IO ()
refused value = check (case parseInterfaceReport (L.toStrict (encode value)) of
  Left _ -> True
  Right _ -> False)

toleranceOf :: String -> Verdict -> Maybe ChannelTolerance
toleranceOf label verdict =
  find ((== ChannelName (fromString label)) . toleranceChannel) (verdictChannelTolerances verdict)
  where fromString = K.toText . K.fromString

spanValue :: Int -> Int -> Value
spanValue start end = object ["start" .= start, "end" .= end]

report :: Value -> Value -> [Value] -> Value -> Value
report left right controls marker = object
  [ "schema" .= (1 :: Int)
  , "mode" .= ("interface-stream" :: String)
  , "subsystem" .= ("synthetic" :: String)
  , "scenario" .= ("round-trip" :: String)
  , "retired_extents" .= [spanValue 16 32]
  , "owned_extents" .= [spanValue 64 96]
  , "stock" .= left
  , "owned" .= right
  , "controls" .= controls
  , "milestone" .= marker
  ]

runValues :: String -> Int -> Int -> Int -> [Value] -> Value
runValues digest start end fetches events = object
  [ "image_sha256" .= digest, "complete" .= True, "events" .= events
  , "fetch_receipts" .= [object ["start" .= start, "end" .= end, "fetches" .= fetches]]
  ]

control :: String -> Value -> Value
control label value = object ["name" .= label, "run" .= value]

channel :: String -> Value -> Bool -> Value
channel label match driven = object
  [ "name" .= label, "match" .= match, "time_driven" .= driven
  , "sources" .= (["test"] :: [String]) ]

-- | A channel declaration with a tail allowance.
channelWithin :: String -> Value -> Bool -> Int -> String -> Value
channelWithin label match driven occurrences reason = case channel label match driven of
  Object value -> Object (KM.insert "tail_allowance"
    (object ["occurrences" .= occurrences, "reason" .= reason]) value)
  value -> value

causal :: Value -> Value -> Value
causal first then_ = object
  [ "first" .= first, "then" .= then_, "sources" .= (["test"] :: [String]) ]

withChannels :: [Value] -> [Value] -> Value -> Value
withChannels declared pairs (Object value) = Object (KM.insert "payload_projection"
  (object [ "schema" .= (1 :: Int), "messages" .= ([] :: [Value])
          , "channels" .= declared, "causal_pairs" .= pairs ]) value)
withChannels _ _ value = value

-- | A channel declaration with an empty source list.
withoutSource :: Value -> Value
withoutSource (Object value) = Object (KM.insert "sources" (Array mempty) value)
withoutSource value = value

channelReportWith :: [Value] -> [Value] -> Value -> Value
channelReportWith declared pairs marker = withChannels declared pairs $
  report (runValues stockDigest 16 32 12 [message 1]) (runValues ownedDigest 64 96 9 [message 1])
    [control "wrong" (runValues wrongDigest 64 96 8 [message 2])] marker

message :: Int -> Value
message operation = object ["kind" .= ("queue-in" :: String), "operation" .= operation]

reply :: Int -> Value
reply entry = object ["kind" .= ("client-reply" :: String), "entry" .= entry]

press :: Int -> Value
press entry = object ["kind" .= ("half-press" :: String), "entry" .= entry]

tick :: Int -> Value
tick n = object ["kind" .= ("tick" :: String), "n" .= n]

at :: String -> Value
at name = object ["milestone" .= name]

objectOf :: Value -> KM.KeyMap Value
objectOf (Object row) = row
objectOf _ = KM.empty

without :: String -> Value -> Value
without key (Object value) = Object (KM.delete (K.fromString key) value)
without _ value = value

isInfix :: String -> String -> Bool
isInfix needle haystack = any (prefix needle) (tails haystack)
  where
    prefix candidate text = take (length candidate) text == candidate
    tails [] = [[]]
    tails current@(_ : rest) = current : tails rest

stockDigest, ownedDigest, wrongDigest :: String
stockDigest = replicate 64 'a'
ownedDigest = replicate 64 'b'
wrongDigest = replicate 64 'c'

timingCase :: Int -> Int -> [Int] -> [Int] -> Value
timingCase count elapsed expectedCallbacks actualCallbacks =
  let stockEvents = timingEvents 10 2 expectedCallbacks 0
      ownedEvents = timingEvents count elapsed actualCallbacks 0
      document = withChannels
        [ channelWithin "ticks" (object ["channel" .= ("ticks" :: String)]) True 6 "original self-normalized tick share"
        , channel "delay" (object ["channel" .= ("delay" :: String)]) False
        , channel "callbacks" (object ["channel" .= ("callbacks" :: String)]) True
        , channel "reply" (object ["channel" .= ("reply" :: String)]) False ] [] $
        report (timingRun stockDigest 16 stockEvents) (timingRun ownedDigest 64 ownedEvents)
          [control "wrong-reply" (timingRun wrongDigest 64 (timingEvents 10 2 expectedCallbacks 99))]
          (object ["name" .= ("end" :: String), "observation" .= max (length stockEvents) (length ownedEvents)])
   in Object (KM.insert "timing_policy" timingPolicyFixture (objectOf document))

timingPolicyFixture :: Value
timingPolicyFixture = object
  [ "tick" .= object ["kind" .= ("tick" :: String)]
  , "period_board_ticks" .= (30000 :: Int), "boundary_error_ticks" .= (2 :: Int)
  , "start_skew_board_ticks" .= (30000 :: Int)
  , "durations" .= [object
      [ "begin" .= object ["kind" .= ("call" :: String), "entry" .= ("delay" :: String)]
      , "end" .= object ["kind" .= ("return" :: String), "entry" .= ("delay" :: String), "status" .= (0 :: Int)] ]]
  , "callbacks" .= object ["kind" .= ("callback" :: String), "target" .= (4096 :: Int)]
  , "cadence_barriers" .=
      [object ["kind" .= ("call" :: String), "entry" .= entry]
      | entry <- ["start", "cancel", "set-reload", "delay", "arm-delay", "disarm-delay", "arm-timer",
          "create-delay", "delete-delay", "create-timer", "delete-timer", "initialize", "shutdown" :: String]]
  , "sources" .= (["synthetic independent board-clock fixture"] :: [String])
  ]

timingRun :: String -> Int -> [Value] -> Value
timingRun digest start events = Object (KM.insert "clock"
  (object ["origin" .= (0 :: Int), "first_tick" .= (30000 :: Int), "end" .= (300000 :: Int)])
  (objectOf (runValues digest start (start + 16) 1 events)))

timingEvents :: Int -> Int -> [Int] -> Int -> [Value]
timingEvents count elapsed callbacks observedReply =
  [object ["kind" .= ("call" :: String), "channel" .= ("delay" :: String), "entry" .= ("delay" :: String), "arguments" .= ([1] :: [Int])]]
  ++ concat
    [ [object ["kind" .= ("tick" :: String), "channel" .= ("ticks" :: String), "increment" .= (1 :: Int)]]
      ++ [object ["kind" .= ("callback" :: String), "channel" .= ("callbacks" :: String), "target" .= (4096 :: Int)] | position `elem` callbacks]
      ++ [object ["kind" .= ("return" :: String), "channel" .= ("delay" :: String), "entry" .= ("delay" :: String), "status" .= (0 :: Int)] | position == elapsed]
    | position <- [1..count] ]
  ++ [object ["kind" .= ("reply" :: String), "channel" .= ("reply" :: String), "value" .= observedReply], at "end"]

changeOwned :: (Value -> Value) -> Value -> Value
changeOwned transform value = case KM.lookup "owned" (objectOf value) of
  Just owned -> Object (KM.insert "owned" (transform owned) (objectOf value))
  Nothing -> error "timing fixture has no owned run"

changeControls :: [Value] -> Value -> Value
changeControls controls value = Object (KM.insert "controls" (toJSON controls) (objectOf value))

changeClock :: Value -> Value -> Value
changeClock clock run = Object (KM.insert "clock" clock (objectOf run))

checkNotEvaluated :: InterfaceReport -> Verdict -> String -> IO ()
checkNotEvaluated parsed verdict reason = do
  check (case verdictInterfaceEvaluation verdict of
    Just (RelationsNotEvaluated detail) -> reason `isInfix` detail
    _ -> False)
  let document = objectOf (interfaceVerdictJson parsed verdict)
      notEvaluated key = case KM.lookup key document of
        Just (Object row) -> KM.lookup "status" row == Just (String "not-evaluated")
          && case KM.lookup "reason" row of
            Just (String detail) -> reason `isInfix` show detail
            _ -> False
        _ -> False
  check (notEvaluated "channel_evaluation" && notEvaluated "causal_evaluation")
  check (KM.lookup "channel_difference" document == Just Null && KM.lookup "causal_violation" document == Just Null)
