{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE OverloadedStrings #-}
-- | The session stop rule's expected sets: from a decoded emulator capture of one route stop, the
-- refusal sites (budgeted guards, storage untrusted, halts, exceptions and the other refusal kinds
-- of the refusal area) that fired per core with their counts, the general heap's break, the
-- trace's rejected normal-operation calls (expected zero) and the FIFO-control guard's ceiling;
-- and the checks of a decoded body capture against them. A site outside the set, a full refusal
-- area, a core whose rejected count exceeds the expected one at any stop, the FIFO-control guard
-- above its ceiling, or a break more than one heap increment above the emulator's is UNEXPECTED;
-- a site in the set that fired more often than expected is reported with both counts.
module Replacement.Trace.Expect
  ( Expected (..), ExpectedSite (..), Fired (..), GuardCheck (..), HeapRow (..)
  , firedSites, rejectedCalls, expectFrom, renderExpected, parseExpected, mergeExpected, selectExpected
  , fifoCeilingBoot, fifoCeilingMenu, fifoCeilingFor, fifoFired
  , checkGuards, guardUnexpected, withGuardCheck
  , heapIncrement, checkHeap, withHeapCheck
  ) where

import Control.Monad (forM)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), eitherDecodeStrict', encode, object, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Char (toLower)
import Data.List (isInfixOf, nub, sortOn)
import Data.Maybe (fromMaybe)
import qualified Data.Vector as V
import Numeric (readHex, showHex)
import Replacement.Trace.Decode (fifoControlSite)

-- | One site that fired on one core: its site word as the decoder prints it, whether it is the
-- exception records' entry (site 0), and its count (the site's counter, the exception count, or the
-- records the area kept when neither exists).
data ExpectedSite = ExpectedSite { siteCore :: Int, siteName :: String, siteExceptions :: Bool, siteCount :: Integer }
  deriving (Eq, Show)

-- | `expectedHeapBreak`: the general heap's break word (0x00829a08) the emulator read at this stop.
-- `expectedRejected`: each core's trace `rejected` count allowed at any stop; `expect` records 0.
-- `expectedFifoCeiling`: the most times the FIFO-control guard (`fifoControlSite`) may have fired
-- by this stop, an optional member of the set: the route's strobe serial reads so far.
data Expected = Expected
  { expectedRoute, expectedStop :: String, expectedSites :: [ExpectedSite], expectedHeapBreak :: Maybe Integer, expectedRejected :: Integer
  , expectedFifoCeiling :: Integer }
  deriving (Eq, Show)

instance ToJSON Expected where
  toJSON e = object
    [ "route" .= expectedRoute e, "stop" .= expectedStop e
    , "cores" .= [ object ["core" .= core, "sites" .= [object ["site" .= siteName s, "exceptions" .= siteExceptions s, "count" .= siteCount s] | s <- sites]]
                 | core <- nub (map siteCore (expectedSites e)), let sites = [s | s <- expectedSites e, siteCore s == core] ]
    , "heap_break" .= (hexWord <$> expectedHeapBreak e)
    , "rejected" .= expectedRejected e
    , "fifo_control_ceiling" .= expectedFifoCeiling e ]

-- | A file without `fifo_control_ceiling` reads the boot stops' ceiling.
instance FromJSON Expected where
  parseJSON = withObject "expected stop" $ \o -> do
    cores <- o .: "cores" :: Parser [Value]
    sites <- fmap concat $ forM cores $ withObject "expected core" $ \c -> do
      core <- c .: "core"
      rows <- c .: "sites" :: Parser [Value]
      forM rows $ withObject "expected site" $ \s -> ExpectedSite core <$> s .: "site" <*> s .: "exceptions" <*> s .: "count"
    heap <- o .:? "heap_break" >>= traverse hexValue
    rejected <- fromMaybe 0 <$> o .:? "rejected"
    ceiling' <- fromMaybe fifoCeilingBoot <$> o .:? "fifo_control_ceiling"
    Expected <$> o .: "route" <*> o .: "stop" <*> pure sites <*> pure heap <*> pure rejected <*> pure ceiling'

-- | The strobe serial reads a route has made by a boot stop, and once the menu has opened.
fifoCeilingBoot, fifoCeilingMenu :: Integer
fifoCeilingBoot = 10
fifoCeilingMenu = 15

-- | The FIFO-control ceiling `expect` writes for route stop `stop`: the menu ceiling when the stop
-- is the route's MENU step (its name says menu) or an earlier stop of the route already has it,
-- else the boot ceiling.
fifoCeilingFor :: String -> String -> [Expected] -> Integer
fifoCeilingFor route stop entries
  | "menu" `isInfixOf` map toLower stop || any (\e -> expectedRoute e == route && expectedFifoCeiling e >= fifoCeilingMenu) entries = fifoCeilingMenu
  | otherwise = fifoCeilingBoot

fifoSiteName :: String
fifoSiteName = "0x" ++ replicate (4 - length digits) '0' ++ digits where digits = showHex fifoControlSite ""

-- | The decoded capture's FIFO-control count and the replaced locals its records hold; a document
-- from before the section reads as none.
fifoFired :: Value -> Either String (Integer, [String])
fifoFired = parseEither $ withObject "decoded capture" $ \o -> o .:? "fifo_control" >>= \case
  Nothing -> pure (0, [])
  Just section -> withObject "fifo_control" (\f -> (,) <$> f .: "count" <*> f .: "values") section

hexWord :: Integer -> String
hexWord value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

hexValue :: String -> Parser Integer
hexValue text = case text of
  '0' : 'x' : digits | [(n, "")] <- readHex digits -> pure n
  _ -> fail ("not a 0x number: " ++ text)

-- | The decoded capture's heap section: the break per stop (index, break) and the merged break.
heapBreaks :: Value -> Either String ([(Int, Maybe Integer)], Maybe Integer, Integer)
heapBreaks = parseEither $ withObject "decoded capture" $ \o -> do
  heap <- o .: "heap"
  base <- heap .: "image_base" >>= hexValue
  merged <- heap .:? "break" >>= traverse hexValue
  stops <- heap .: "stops" :: Parser [Value]
  rows <- forM stops $ withObject "heap stop" $ \s -> (,) <$> s .: "stop" <*> (s .:? "break" >>= traverse hexValue)
  pure (rows, merged, base)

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
  pure ([f | f <- fired, siteCount (firedSite f) > 0, siteName (firedSite f) /= fifoSiteName || siteExceptions (firedSite f)], [(core, dropped) | (core, dropped, _) <- coreRows])

-- | Each core's trace `rejected` count per stop of a decoded capture, (stop, core, count): the
-- larger of the stop's status and status re-read; stops without a status read are left out.
rejectedCalls :: Value -> Either String [(Int, Int, Integer)]
rejectedCalls = parseEither $ withObject "decoded capture" $ \o -> do
  stops <- o .: "stops" :: Parser [Value]
  fmap concat $ forM stops $ withObject "stop" $ \s -> do
    k <- s .: "stop"
    reads' <- mapM (\key -> fromMaybe [] <$> (s .:? key :: Parser (Maybe [Value]))) ["status", "status_again"]
    counts <- forM reads' $ \statuses -> forM statuses $ withObject "status" (.: "rejected")
    pure [ (k, core, maximum values)
         | (core, values) <- zip [0 ..] (transposeCounts counts), not (null values) ]
  where
    transposeCounts :: [[Integer]] -> [[Integer]]
    transposeCounts rows = [[row !! core | row <- rows, core < length row] | core <- [0 .. maximum (0 : map length rows) - 1]]

-- | The expected set of route `route`, stop `stop`, from a decoded emulator capture: the sites
-- that fired and the heap break, both as of its latest stop, no rejected calls, and the
-- FIFO-control ceiling `fifoCeiling` (the guard itself is optional, never in the sites).
expectFrom :: String -> String -> Integer -> Value -> Either String Expected
expectFrom route stop fifoCeiling decoded = do
  (fired, _) <- firedSites decoded
  (_, heap, _) <- heapBreaks decoded
  pure (Expected route stop (sortOn (\s -> (siteCore s, siteName s, siteExceptions s)) (map firedSite fired)) heap 0 fifoCeiling)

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

-- | Compares the sites that fired in a decoded capture with the expected set, each core's rejected
-- calls at every stop with the expected count, and the FIFO-control guard's count with its ceiling.
checkGuards :: Expected -> Value -> Either String GuardCheck
checkGuards expected decoded = do
  (fired, dropped) <- firedSites decoded
  rejected <- rejectedCalls decoded
  (fifoCount, fifoValues) <- fifoFired decoded
  let key s = (siteCore s, siteName s, siteExceptions s)
      expectedCount s = lookup (key s) [(key e, siteCount e) | e <- expectedSites expected]
      siteFields s = ["core" .= siteCore s, "site" .= siteName s, "exceptions" .= siteExceptions s]
      over' = [(k, core, n) | (k, core, n) <- rejected, n > expectedRejected expected]
      unexpected =
        [ object (("what" .= ("site" :: String)) : siteFields s ++ ["count" .= siteCount s, "records" .= firedRecords f])
        | f <- fired, let s = firedSite f, expectedCount s == Nothing ]
        ++ [ object ["what" .= ("refusal-area-full" :: String), "core" .= core, "dropped" .= n] | (core, n) <- dropped, n > 0 ]
        ++ [ object ["what" .= ("rejected" :: String), "core" .= core, "count" .= maximum counts, "expected" .= expectedRejected expected, "first_stop" .= minimum stops]
           | core <- nub [core | (_, core, _) <- over'], let stops = [k | (k, c, _) <- over', c == core], let counts = [n | (_, c, n) <- over', c == core] ]
        ++ [ object ["what" .= ("fifo-control" :: String), "site" .= fifoSiteName, "count" .= fifoCount, "ceiling" .= expectedFifoCeiling expected, "values" .= fifoValues]
           | fifoCount > expectedFifoCeiling expected ]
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
      , "fifo_control_ceiling" .= expectedFifoCeiling expected
      , "meaning" .= ("refusal sites that fired at this read against the emulator's set for this route and stop: a site outside it, a full refusal area, a core whose trace rejected count (normal-operation calls dropped for out-of-range arguments) exceeds the expected count (0) at any stop, or the FIFO-control guard (0x0397, optional: stock's interrupt window, timing the emulator cannot predict) firing more often than the route's strobe serial reads by the stop is UNEXPECTED; over_expected sites are in the set but fired more often; counts are each site's counter, the exception count, or the records the area kept" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ map (toJSON . alertText) (checkUnexpected check)))
    alertText v = case v of
      Object u | KM.lookup "what" u == Just "refusal-area-full" -> stopText ++ "REFUSAL AREA FULL on core " ++ shown (KM.lookup "core" u) ++ ", " ++ shown (KM.lookup "dropped" u) ++ " dropped"
      Object u | KM.lookup "what" u == Just "rejected" -> stopText ++ "core " ++ shown (KM.lookup "core" u) ++ " rejected " ++ shown (KM.lookup "count" u)
        ++ " normal-operation call(s) for out-of-range arguments (expected " ++ shown (KM.lookup "expected" u) ++ "), first at capture " ++ shown (KM.lookup "first_stop" u)
      Object u | KM.lookup "what" u == Just "fifo-control" -> stopText ++ "FIFO-control guard fired " ++ shown (KM.lookup "count" u)
        ++ " time(s), over the ceiling " ++ shown (KM.lookup "ceiling" u) ++ " (the route's strobe serial reads by this stop)"
      Object u -> stopText ++ "site " ++ shown (KM.lookup "site" u) ++ " on core " ++ shown (KM.lookup "core" u) ++ " fired " ++ shown (KM.lookup "count" u) ++ " time(s)"
      _ -> stopText
    stopText = "UNEXPECTED at stop " ++ expectedStop expected ++ ": "
    shown (Just (String s)) = filter (/= '"') (show s)
    shown (Just (Number n)) = show (round n :: Integer)
    shown _ = "?"
withGuardCheck _ _ _ other = other

-- | The general heap's growth step: `rb_heap`/newlib extend the break in 0x1000-byte increments.
heapIncrement :: Integer
heapIncrement = 0x1000

-- | One stop's heap break beside the emulator's for its route stop; `heapRowAlert` when it is more
-- than one increment above.
data HeapRow = HeapRow { heapRowJson :: Value, heapRowAlert :: Maybe String }

-- | Each named stop (capture index, its expected entry) of a decoded capture against the
-- emulator's break for that route stop; the margin is the image base minus the break.
checkHeap :: [(Int, Expected)] -> Value -> Either String [HeapRow]
checkHeap named decoded = do
  (rows, _, base) <- heapBreaks decoded
  pure
    [ HeapRow (object
        [ "stop" .= k, "route_stop" .= expectedStop e, "break" .= (hexWord <$> brk), "margin" .= ((base -) <$> brk)
        , "expected_break" .= (hexWord <$> expectedHeapBreak e), "expected_margin" .= ((base -) <$> expectedHeapBreak e)
        , "above_expected" .= above, "unexpected" .= isJust' alert ])
        alert
    | (k, e) <- named
    , let brk = lookup k rows >>= id
          above = (-) <$> brk <*> expectedHeapBreak e
          alert = case (brk, expectedHeapBreak e, above) of
            (Just b, Just x, Just d) | d > heapIncrement ->
              Just ("UNEXPECTED at stop " ++ show k ++ " (" ++ expectedStop e ++ "): heap break " ++ hexWord b ++ " is " ++ show d ++ " B above the emulator's "
                ++ hexWord x ++ " (margin " ++ show (base - b) ++ " B against " ++ show (base - x) ++ " B), more than one 0x1000 increment; full plan once, then battery removal")
            _ -> Nothing ]
  where isJust' = maybe False (const True)

-- | The decoded document with `expected_heap` and an UNEXPECTED alert per stop over the limit.
withHeapCheck :: FilePath -> [HeapRow] -> Value -> Value
withHeapCheck file rows (Object o) = Object (KM.insert "expected_heap" report (KM.insert "alerts" alerts o))
  where
    report = object
      [ "file" .= file, "increment" .= heapIncrement, "stops" .= map heapRowJson rows
      , "verdict" .= (if any (maybe False (const True) . heapRowAlert) rows then "unexpected" else "clean" :: String)
      , "meaning" .= ("the general heap's break (word 0x00829a08) at each named stop beside the emulator's for that route stop; margin = image base - break; a break more than one 0x1000 increment above the emulator's is UNEXPECTED" :: String) ]
    existing = case KM.lookup "alerts" o of Just (Array a) -> V.toList a; _ -> []
    alerts = Array (V.fromList (existing ++ [toJSON a | Just a <- map heapRowAlert rows]))
withHeapCheck _ _ other = other
