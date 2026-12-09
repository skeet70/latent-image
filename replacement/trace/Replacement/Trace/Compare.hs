{-# LANGUAGE OverloadedStrings #-}
-- | Two decoded captures of the same route, the emulator's and the body's: per interface what one
-- side used that the other did not, where order or results differ, and what never completed.
module Replacement.Trace.Compare (Run (..), Incomplete (..), incomplete, compareRuns) where

import Data.Aeson (FromJSON (..), Value, object, withObject, (.:), (.=))
import Data.Aeson.Types (Parser)
import Data.List (nub, sort)
import qualified Data.Map.Strict as M
import Data.Maybe (mapMaybe)
import qualified Data.Set as S
import Data.Word (Word8)
import Replacement.Trace.Decode

data Run = Run { runEvents :: [Event], runCounters :: [CounterValue], runGaps :: [Gap], runMissing :: Int }

instance FromJSON Run where
  parseJSON = withObject "decoded capture" $ \o -> do
    missing <- o .: "missing_windows" :: Parser [Value]
    Run <$> o .: "events" <*> o .: "counters" <*> o .: "gaps" <*> pure (length missing)

-- | A retained entry with no return, or a completion that timed out.
data Incomplete = Incomplete { incompleteCore :: Int, incompleteInterface :: String, incompleteIndex :: Integer, incompleteStatus :: String }
  deriving (Eq, Show)

interfaces :: Run -> S.Set String
interfaces run = S.fromList (map eventInterface (runEvents run) ++ ["counter " ++ counterLabel c | c <- runCounters run])

-- | First uses of each interface on one core, in stream order (keep-first, then wrapping).
firstUses :: Run -> Int -> [String]
firstUses run core = nub [eventInterface e | e <- runEvents run, eventCore e == core]

results :: Run -> M.Map String [String]
results run = M.fromListWith (flip (++)) [(eventInterface e, [r]) | e <- runEvents run, Just r <- [eventResult e]]

-- | Retained entries without a later return in the same core and context (innermost first), and
-- completion timeouts. An entry before records the rings lost is `unknown`, not `open`.
incomplete :: Run -> [Incomplete]
incomplete run = concatMap perCore (nub (map eventCore (runEvents run)))
  where
    perCore core =
      let events = [e | e <- runEvents run, eventCore e == core]
          lost = or [gapKeepFull g && gapWrappingLost g > 0 | g <- runGaps run, gapCore g == core]
          step :: M.Map Word8 [Event] -> Event -> M.Map Word8 [Event]
          step stacks e = case eventKind e of
            "retained-enter" -> M.insertWith (++) (eventContext e) [e] stacks
            "retained-return" -> M.adjust (dropMatch (eventInterface e)) (eventContext e) stacks
            _ -> stacks
          dropMatch name stack = case break ((== name) . eventInterface) stack of
            (above, _ : below) -> above ++ below
            (above, []) -> above
          open = concat (M.elems (foldl step M.empty events))
          status e = if lost && eventRing e == "keep-first" then "unknown: records lost after it" else "open"
      in [Incomplete core (eventInterface e) (eventIndex e) (status e) | e <- reverse open]
         ++ [Incomplete core (eventInterface e) (eventIndex e) "timed out" | e <- events, eventKind e == "completion-timeout"]

incompleteJson :: Incomplete -> Value
incompleteJson i = object ["core" .= incompleteCore i, "interface" .= incompleteInterface i, "index" .= incompleteIndex i, "status" .= incompleteStatus i]

compareRuns :: Run -> Run -> Value
compareRuns emulator body = object
  [ "missing_windows" .= object ["emulator" .= runMissing emulator, "body" .= runMissing body]
  , "used_only_by_body" .= S.toList (interfaces body S.\\ interfaces emulator)
  , "used_only_by_emulator" .= S.toList (interfaces emulator S.\\ interfaces body)
  , "order" .= mapMaybe order cores
  , "results" .= [ object ["interface" .= name, "emulator" .= e, "body" .= b]
                 | (name, (e, b)) <- M.toList (M.intersectionWith (,) (results emulator) (results body)), e /= b ]
  , "counters" .= [ object ["name" .= name, "emulator" .= e, "body" .= b]
                  | (name, (e, b)) <- M.toList (M.intersectionWith (,) (counterTotals emulator) (counterTotals body)), e /= b ]
  , "never_completed" .= object ["emulator" .= map incompleteJson incompleteEmulator, "body" .= map incompleteJson incompleteBody]
  , "incomplete_only_on_body" .= S.toList (S.fromList (map incompleteInterface incompleteBody) S.\\ S.fromList (map incompleteInterface incompleteEmulator))
  ]
  where
    cores = sort (nub (map eventCore (runEvents emulator ++ runEvents body)))
    common = interfaces emulator `S.intersection` interfaces body
    order core =
      let e = filter (`S.member` common) (firstUses emulator core)
          b = filter (`S.member` common) (firstUses body core)
      in if e == b then Nothing else Just (object
           ["core" .= core, "emulator" .= e, "body" .= b, "first_difference" .= length (takeWhile id (zipWith (==) e b))])
    counterTotals run = M.fromListWith (+) [(counterLabel c, toInteger (counterValue c)) | c <- runCounters run]
    incompleteEmulator = incomplete emulator
    incompleteBody = incomplete body
