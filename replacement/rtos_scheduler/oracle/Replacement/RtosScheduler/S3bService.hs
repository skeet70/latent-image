module Replacement.RtosScheduler.S3bService
  ( Service (..)
  , ServiceSelection
  , allServices
  , parseServiceSelection
  , selects
  , boundSymbols
  , checkPartition
  ) where

import qualified Data.Set as Set

data Service = Activate | InterruptActivate | CancelActivation | Wake | InterruptWake | CancelWake deriving (Eq, Ord, Show, Enum, Bounded)

-- | Domain-B flag and service of each selected S3b service.
newtype ServiceSelection = ServiceSelection (Set.Set (Bool, Service)) deriving (Eq, Show)

allServices :: ServiceSelection
allServices = ServiceSelection (Set.fromList [(b, s) | b <- [False, True], s <- [minBound .. maxBound]])

-- | Parses a comma-separated list of @A:Service@ or @B:Service@.
parseServiceSelection :: String -> Either String ServiceSelection
parseServiceSelection text = ServiceSelection . Set.fromList <$> traverse item (splitOn ',' text)
  where
    item (domain : ':' : name) = (,) <$> parseDomain domain <*> parseService name
    item other = Left ("service selection item is not DOMAIN:SERVICE: " ++ show other)
    parseDomain 'A' = Right False
    parseDomain 'B' = Right True
    parseDomain other = Left ("service selection domain is not A or B: " ++ show other)
    parseService name = case [s | s <- [minBound .. maxBound], show s == name] of
      [s] -> Right s
      _ -> Left ("unknown S3b service: " ++ show name)

selects :: ServiceSelection -> Bool -> Service -> Bool
selects (ServiceSelection chosen) b s = Set.member (b, s) chosen

-- | The linked entry symbol of a service, as named in carriers.json.
serviceSymbol :: Service -> String
serviceSymbol s = case s of
  Activate -> "xm1_s3b_activate"
  InterruptActivate -> "xm1_s3b_interrupt_activate"
  CancelActivation -> "xm1_s3b_cancel_activation"
  Wake -> "xm1_s3b_wake"
  InterruptWake -> "xm1_s3b_interrupt_wake"
  CancelWake -> "xm1_s3b_cancel_wake"

-- | The entry symbols a split's judge binds in one domain.
boundSymbols :: ServiceSelection -> Bool -> [String]
boundSymbols (ServiceSelection chosen) b = [serviceSymbol s | (b', s) <- Set.toAscList chosen, b' == b]

-- | Refuses splits unless every service of both domains is selected by exactly one of them.
checkPartition :: [ServiceSelection] -> Either String ()
checkPartition splits = case [(key, count) | key <- Set.toAscList everyService, let count = length [() | ServiceSelection chosen <- splits, Set.member key chosen], count /= 1] of
  [] -> Right ()
  bad -> Left ("S3b splits do not bind each service once: " ++ show bad)
  where
    ServiceSelection everyService = allServices

splitOn :: Char -> String -> [String]
splitOn separator text = case break (== separator) text of
  (part, []) -> [part]
  (part, _ : rest) -> part : splitOn separator rest
