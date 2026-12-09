{-# LANGUAGE OverloadedStrings #-}
-- | The session stop rule's expected guard set: from a decoded emulator capture of one route stop,
-- the refusal sites (budgeted guards, storage untrusted, halts, exceptions and the other refusal
-- kinds of the refusal area) that fired per core with their counts; and the check of a decoded body
-- capture against it. A site outside the set, or a full refusal area, is UNEXPECTED; a site in the
-- set that fired more often than expected is reported with both counts.
module Replacement.Trace.Expect
  ( Expected (..), ExpectedSite (..), Fired (..), GuardCheck (..)
  , firedSites, expectFrom, renderExpected, parseExpected, mergeExpected, selectExpected
  , checkGuards, guardUnexpected, withGuardCheck
  ) where

import Control.Monad (forM)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), eitherDecodeStrict', encode, object, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (nub, sortOn)
import Data.Maybe (fromMaybe)
import qualified Data.Vector as V

-- | One site that fired on one core: its site word as the decoder prints it, whether it is the
-- exception records' entry (site 0), and its count (the site's counter, the exception count, or the
-- records the area kept when neither exists).
data ExpectedSite = ExpectedSite { siteCore :: Int, siteName :: String, siteExceptions :: Bool, siteCount :: Integer }
  deriving (Eq, Show)

data Expected = Expected { expectedRoute, expectedStop :: String, expectedSites :: [ExpectedSite] }
  deriving (Eq, Show)

instance ToJSON Expected where
  toJSON e = object
    [ "route" .= expectedRoute e, "stop" .= expectedStop e
    , "cores" .= [ object ["core" .= core, "sites" .= [object ["site" .= siteName s, "exceptions" .= siteExceptions s, "count" .= siteCount s] | s <- sites]]
                 | core <- nub (map siteCore (expectedSites e)), let sites = [s | s <- expectedSites e, siteCore s == core] ] ]

instance FromJSON Expected where
  parseJSON = withObject "expected stop" $ \o -> do
    cores <- o .: "cores" :: Parser [Value]
    sites <- fmap concat $ forM cores $ withObject "expected core" $ \c -> do
      core <- c .: "core"
      rows <- c .: "sites" :: Parser [Value]
      forM rows $ withObject "expected site" $ \s -> ExpectedSite core <$> s .: "site" <*> s .: "exceptions" <*> s .: "count"
    Expected <$> o .: "route" <*> o .: "stop" <*> pure sites

-- | A site that fired in a decoded capture, with the records the refusal area kept for it.
data Fired = Fired { firedSite :: ExpectedSite, firedRecords :: [Value] }

-- | The decoded capture's fired sites (its merged `refusals`, the latest stop's) and each core's
-- dropped count.
firedSites :: Value -> Either String ([Fired], [(Int, Integer)])
firedSites = parseEither $ withObject "decoded capture" $ \o -> do
  refusals <- o .: "refusals"
  sites <- refusals .: "sites" :: Parser [Value]
  cores <- refusals .: "cores" :: Parser [Value]
  coreRows <- forM cores $ withObject "refusal core" $ \c -> do
    core <- c .: "core"
    dropped <- c .:? "dropped"
    records <- c .: "records" :: Parser [Value]
    keyed <- forM records $ withObject "refusal record" $ \r -> do
      site <- r .: "site"
      kind <- r .: "kind"
      pure ((site, kind == ("exception" :: String)), Object r)
    pure (core, fromMaybe 0 dropped, keyed)
  fired <- fmap concat $ forM sites $ withObject "refusal site" $ \s -> do
    site <- s .: "site"
    exceptions <- s .: "exceptions"
    rows <- s .: "cores" :: Parser [Value]
    forM rows $ withObject "refusal site core" $ \c -> do
      core <- c .: "core"
      held <- c .: "records"
      count <- c .:? "count"
      let records = [r | (k, _, keyed) <- coreRows, k == core, (key, r) <- keyed, key == (site, exceptions)]
      pure (Fired (ExpectedSite core site exceptions (fromMaybe held count)) records)
  pure ([f | f <- fired, siteCount (firedSite f) > 0], [(core, dropped) | (core, dropped, _) <- coreRows])

-- | The expected set of route `route`, stop `stop`, from a decoded emulator capture.
expectFrom :: String -> String -> Value -> Either String Expected
expectFrom route stop decoded = do
  (fired, _) <- firedSites decoded
  pure (Expected route stop (sortOn (\s -> (siteCore s, siteName s, siteExceptions s)) (map firedSite fired)))

renderExpected :: [Expected] -> B.ByteString
renderExpected entries = L.toStrict (encode (object ["expected" .= entries])) <> "\n"

parseExpected :: B.ByteString -> Either String [Expected]
parseExpected bytes = eitherDecodeStrict' bytes >>= parseEither (withObject "expected sets" (.: "expected"))

-- | Adds `entry` to `entries`, replacing the entry of the same route and stop.
mergeExpected :: Expected -> [Expected] -> [Expected]
mergeExpected entry entries = [e | e <- entries, (expectedRoute e, expectedStop e) /= (expectedRoute entry, expectedStop entry)] ++ [entry]

-- | The entry for stop `stop`, and route `route` when given; refuses none or several.
selectExpected :: String -> Maybe String -> [Expected] -> Either String Expected
selectExpected stop route entries = case [e | e <- entries, expectedStop e == stop, maybe True (== expectedRoute e) route] of
  [e] -> Right e
  [] -> Left ("the expected file has no stop " ++ stop ++ maybe "" (" on route " ++) route)
  _ -> Left ("the expected file has stop " ++ stop ++ " on several routes; name one with --route")

data GuardCheck = GuardCheck { checkUnexpected, checkOver, checkQuiet :: [Value] }

guardUnexpected :: GuardCheck -> Bool
guardUnexpected = not . null . checkUnexpected

-- | Compares the sites that fired in a decoded capture with the expected set.
checkGuards :: Expected -> Value -> Either String GuardCheck
checkGuards expected decoded = do
  (fired, dropped) <- firedSites decoded
  let key s = (siteCore s, siteName s, siteExceptions s)
      expectedCount s = lookup (key s) [(key e, siteCount e) | e <- expectedSites expected]
      siteFields s = ["core" .= siteCore s, "site" .= siteName s, "exceptions" .= siteExceptions s]
      unexpected =
        [ object (("what" .= ("site" :: String)) : siteFields s ++ ["count" .= siteCount s, "records" .= firedRecords f])
        | f <- fired, let s = firedSite f, expectedCount s == Nothing ]
        ++ [ object ["what" .= ("refusal-area-full" :: String), "core" .= core, "dropped" .= n] | (core, n) <- dropped, n > 0 ]
      over = [ object (siteFields s ++ ["count" .= siteCount s, "expected_count" .= n])
             | f <- fired, let s = firedSite f, Just n <- [expectedCount s], siteCount s > n ]
      quiet = [object (siteFields e ++ ["expected_count" .= siteCount e]) | e <- expectedSites expected, key e `notElem` map (key . firedSite) fired]
  pure (GuardCheck unexpected over quiet)

-- | The decoded document with `expected_guards` and an UNEXPECTED alert per unexpected entry.
withGuardCheck :: FilePath -> Expected -> GuardCheck -> Value -> Value
withGuardCheck file expected check (Object o) = Object (KM.insert "expected_guards" report (KM.insert "alerts" alerts o))
  where
    report = object
      [ "file" .= file, "route" .= expectedRoute expected, "stop" .= expectedStop expected
      , "verdict" .= (if guardUnexpected check then "unexpected" else "clean" :: String)
      , "unexpected" .= checkUnexpected check, "over_expected" .= checkOver check, "expected_not_fired" .= checkQuiet check
      , "meaning" .= ("refusal sites that fired at this read against the emulator's set for this route and stop: a site outside it or a full refusal area is UNEXPECTED; over_expected sites are in the set but fired more often; counts are each site's counter, the exception count, or the records the area kept" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ map (toJSON . alertText) (checkUnexpected check)))
    alertText v = case v of
      Object u | KM.lookup "what" u == Just "refusal-area-full" -> stopText ++ "REFUSAL AREA FULL on core " ++ shown (KM.lookup "core" u) ++ ", " ++ shown (KM.lookup "dropped" u) ++ " dropped"
      Object u -> stopText ++ "site " ++ shown (KM.lookup "site" u) ++ " on core " ++ shown (KM.lookup "core" u) ++ " fired " ++ shown (KM.lookup "count" u) ++ " time(s)"
      _ -> stopText
    stopText = "UNEXPECTED at stop " ++ expectedStop expected ++ ": "
    shown (Just (String s)) = filter (/= '"') (show s)
    shown (Just (Number n)) = show (round n :: Integer)
    shown _ = "?"
withGuardCheck _ _ _ other = other
