{-# LANGUAGE OverloadedStrings #-}

-- | Per-endpoint SPI1 comparison of scanout-pair roles recorded with the chip-select ports and a watch at 0x64a7f8.
--
-- Usage: spi1-endpoints ID4_IMAGE OUT.json INPUTS [--cut LABEL] PAIR..., where each PAIR names INPUTS/PAIR-stock and
-- INPUTS/PAIR-owned, each holding receipt.json, extra-banks.json and store-hits.json.
--
-- A transfer starts at the SPI1 store at pc 0x64a7f8 (driver_open_output_descriptor); the store-hits.json entries
-- at that pc whose r2 (the store's address) lies in the SPI1 bank are those stores in order, giving each transfer's task and
-- stack. The endpoint is the first chip-select store after the start: port 11 (0xfff892c0) is the LCD; port 12
-- (0xfff89300) is the codec when the transfer's first clock store has low half 4, otherwise backup. Each transfer's
-- sequence is its ordered SPI1 and chip-select stores, address and value. A chip-select store is a store to either
-- port whose write mask holds bit 3 (0x80000); port 11 bit 2 is the SPI0 charge endpoint's select. Rows stop at the
-- route's cut checkpoint (`play-5` on PLAY, `final` otherwise), as in `scanout-pair transactions`, or at `--cut LABEL`.
-- A transfer is finished when the next one starts. Finished transfers compare whole, up to the last one both roles
-- finished. The first one after them compares as far as the shorter role got, and one role may have started one more.
module Main (main) where

import Control.Monad (when)
import Data.Aeson (Value (..), object, (.=))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser, listParser, parseEither, withObject, (.:))
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (findIndex, intercalate, isPrefixOf, sortOn)
import Data.Maybe (fromMaybe, isNothing)
import qualified Data.Set as S
import qualified Data.Text as T
import qualified Data.Vector as V
import Numeric (showHex)
import System.Environment (getArgs)
import System.Exit (die)

start, spi1Low, spi1High, clockPort, dataPort, lcdSelect, port12Select, selectMask, imageBase :: Integer
start = 0x64a7f8
spi1Low = 0xfff84040
spi1High = 0xfff84080
clockPort = 0xfff84044
dataPort = 0xfff8405c
lcdSelect = 0xfff892c0
port12Select = 0xfff89300
selectMask = 0x80000
imageBase = 0x61c400

data Row = Row {rowWrite :: Bool, rowCpu :: Integer, rowPc :: Integer, rowAddress :: Integer, rowValue :: Integer}

data Hit = Hit {hitTask :: Value, hitTick :: Value, hitStack :: [Integer]}

data Transfer = Transfer
  { transferIndex :: Int
  , transferSelect :: Maybe Integer
  , transferClock :: Maybe Integer
  , transferStores :: [(Integer, Integer)]
  , transferEndpoint :: String
  , transferTask :: Value
  , transferTick :: Value
  , transferCallers :: [Integer]
  }

hex :: Integer -> String
hex n = "0x" ++ showHex n ""

-- | The flat objects of a JSON array of objects whose values are integers or booleans, in order.
flatObjects :: B.ByteString -> [[(B.ByteString, B.ByteString)]]
flatObjects bytes = case C.uncons (C.dropWhile (/= '{') bytes) of
  Nothing -> []
  Just (_, rest) ->
    let (body, after) = C.break (== '}') rest
     in [field pair | pair <- C.split ',' body] : flatObjects (C.drop 1 after)
  where
    field pair = let (key, value) = C.break (== ':') pair in (C.filter (/= '"') (C.strip key), C.strip (C.drop 1 value))

parseRow :: [(B.ByteString, B.ByteString)] -> Either String Row
parseRow fields = Row <$> boolean "write" <*> integer "cpu" <*> integer "pc" <*> integer "address" <*> integer "value"
  where
    look key = maybe (Left ("row without " ++ C.unpack key)) Right (lookup key fields)
    integer key = look key >>= \raw -> case C.readInteger raw of
      Just (n, rest) | B.null rest -> Right n
      _ -> Left ("row " ++ C.unpack key ++ " is not an integer")
    boolean key = look key >>= \raw -> case raw of
      "true" -> Right True
      "false" -> Right False
      _ -> Left ("row " ++ C.unpack key ++ " is not a boolean")

decodeFile :: FilePath -> (Value -> Parser a) -> IO a
decodeFile path parser = do
  bytes <- L.readFile path
  value <- either (die . ((path ++ ": ") ++)) pure (J.eitherDecode bytes)
  either (die . ((path ++ ": ") ++)) pure (parseEither parser value)

cutRows :: Maybe T.Text -> FilePath -> IO Int
cutRows chosen directory = decodeFile (directory ++ "/receipt.json") $ withObject "receipt" $ \o -> do
  route <- o .: "route"
  checkpoints <- o .: "checkpoints"
  let label = fromMaybe (if route == ("sd-play" :: T.Text) then "play-5" else "final") chosen
  rows <- mapM (withObject "checkpoint" (\c -> (,) <$> c .: "label" <*> c .: "extra_rows")) checkpoints
  maybe (fail ("no " ++ T.unpack label ++ " checkpoint")) pure (lookup label rows)

spi1Hits :: FilePath -> IO [Hit]
spi1Hits directory = do
  hits <- decodeFile (directory ++ "/store-hits.json") $ listParser $ withObject "store hit" $ \o -> do
    registers <- o .: "registers"
    pc <- o .: "pc"
    hit <- Hit <$> o .: "task" <*> o .: "tick" <*> o .: "stack"
    pure (pc :: Integer, registers !! 2 :: Integer, hit)
  pure [hit | (pc, address, hit) <- hits, pc == start, spi1Low <= address, address < spi1High]

-- | A stack word is a return address when the id4 word before it is an A32 BL.
isReturn :: B.ByteString -> Integer -> Bool
isReturn image word =
  word `mod` 4 == 0 && offset >= 0 && offset < fromIntegral (B.length image) - 4
    && (instruction `shiftR` 24) .&. 0xf == 0xb && instruction `shiftR` 28 /= 0xf
  where
    offset = word - 4 - imageBase
    at k = fromIntegral (B.index image (fromIntegral offset + k)) :: Integer
    instruction = at 0 .|. at 1 `shiftL` 8 .|. at 2 `shiftL` 16 .|. at 3 `shiftL` 24

transfers :: B.ByteString -> Maybe T.Text -> FilePath -> IO [Transfer]
transfers image chosen directory = do
  cut <- cutRows chosen directory
  bytes <- B.readFile (directory ++ "/extra-banks.json")
  rows <- either die pure (mapM parseRow (take cut (flatObjects bytes)))
  hits <- spi1Hits directory
  let collected = reverse (finish (foldl step (Nothing, []) rows))
      finish (current, done) = maybe done (: done) current
      step (current, done) row
        | not (rowWrite row) || rowCpu row /= 0 = (current, done)
        | not inSpi1 && (address `notElem` [lcdSelect, port12Select] || rowValue row .&. selectMask == 0) = (current, done)
        | inSpi1 && rowPc row == start = let closed = maybe done (: done) current in (Just (record (fresh (length closed))), closed)
        | otherwise = (record <$> current, done)
        where
          address = rowAddress row
          inSpi1 = spi1Low <= address && address < spi1High
          fresh index = Transfer index Nothing Nothing [] "" Null Null []
          record t = t
            { transferStores = (address, rowValue row) : transferStores t
            , transferClock = if address == clockPort && isNothing (transferClock t) then Just (rowValue row) else transferClock t
            , transferSelect =
                if address `elem` [lcdSelect, port12Select] && isNothing (transferSelect t) then Just address else transferSelect t
            }
  when (length collected > length hits) $
    die (directory ++ ": " ++ show (length collected) ++ " transfers against " ++ show (length hits) ++ " watch hits")
  pure (zipWith (attribute image) (map ordered collected) hits)
  where
    ordered t = t {transferStores = reverse (transferStores t)}

attribute :: B.ByteString -> Transfer -> Hit -> Transfer
attribute image t hit = t
  { transferEndpoint = endpoint
  , transferTask = hitTask hit
  , transferTick = hitTick hit
  , transferCallers = take 6 [word - 4 | word <- hitStack hit, isReturn image word]
  }
  where
    endpoint
      | transferSelect t == Just lcdSelect = "lcd"
      | transferSelect t == Just port12Select = if fmap (.&. 0xffff) (transferClock t) == Just 4 then "codec" else "backup"
      | otherwise = "unselected"

dataOf :: Transfer -> [Integer]
dataOf t = [value | (address, value) <- transferStores t, address == dataPort]

describe :: Maybe Transfer -> Int -> Value
describe Nothing _ = Null
describe (Just t) index = object
  [ "index" .= index
  , "endpoint" .= transferEndpoint t
  , "task" .= transferTask t
  , "tick" .= transferTick t
  , "call_sites" .= map hex (transferCallers t)
  , "clock" .= fmap hex (transferClock t)
  , "data" .= map hex (dataOf t)
  ]

-- | Python's `str` of a task, the order S4Endpoints' JSON lists a role's tasks in.
taskKey :: Value -> String
taskKey (Array items) | not (V.null items) = "(" ++ intercalate ", " (map number (V.toList items)) ++ (if V.length items == 1 then ",)" else ")")
  where
    number (Number n) = show (truncate n :: Integer)
    number other = show other
taskKey _ = "None"

taskValue :: Value -> Value
taskValue task@(Array items) | not (V.null items) = task
taskValue _ = Null

summary :: B.ByteString -> Maybe T.Text -> FilePath -> String -> IO Value
summary image chosen inputs pair = do
  stock <- transfers image chosen (inputs ++ "/" ++ pair ++ "-stock")
  owned <- transfers image chosen (inputs ++ "/" ++ pair ++ "-owned")
  let compared = max 0 (min (length stock) (length owned) - 1)
      (stockDone, stockTail) = splitAt compared stock
      (ownedDone, ownedTail) = splitAt compared owned
      tailsAgree = abs (length stock - length owned) <= 1 && case (stockTail, ownedTail) of
        (x : _, y : _) -> let (a, b) = (transferStores x, transferStores y) in a `isPrefixOf` b || b `isPrefixOf` a
        (a, b) -> null a && null b
      endpoints = S.toAscList (S.fromList (map transferEndpoint (stockDone ++ ownedDone)))
      perEndpoint endpoint =
        let pick = filter ((== endpoint) . transferEndpoint)
            (a, b) = (pick stockDone, pick ownedDone)
            tasks ts = map snd (sortOn fst (S.toList (S.fromList [(taskKey (transferTask t), J.encode (taskValue (transferTask t))) | t <- ts])))
            decoded = map (fromMaybe Null . J.decode)
            differences =
              [ object
                  [ "endpoint_position" .= position
                  , "stock_transfer" .= transferIndex x
                  , "owned_transfer" .= transferIndex y
                  , "store" .= first
                  , "stock" .= store x
                  , "owned" .= store y
                  ]
              | (position, x, y) <- zip3 [0 :: Int ..] a b
              , transferStores x /= transferStores y
              , let first = fromMaybe (min (length (transferStores x)) (length (transferStores y)))
                      (findIndex id (zipWith (/=) (transferStores x) (transferStores y)))
                    store t = case drop first (transferStores t) of
                      (address, value) : _ -> Just [hex address, hex value]
                      [] -> Nothing
              ]
         in ( K.fromString endpoint
            , object
                [ "transfers" .= object ["stock" .= length a, "owned" .= length b]
                , "tasks" .= object ["stock" .= decoded (tasks a), "owned" .= decoded (tasks b)]
                , "data_sequences_equal" .= (map dataOf a == map dataOf b)
                , "data_first_difference" .= findIndex id (zipWith (/=) (map dataOf a) (map dataOf b))
                , "store_sequences_equal" .= (map transferStores a == map transferStores b)
                , "store_differences" .= take 16 differences
                ]
            )
      key t = (transferEndpoint t, transferStores t)
      tailOf ts = [describe (Just t) i | (i, t) <- zip [compared ..] ts]
      at ts i = if i < length ts then Just (ts !! i) else Nothing
      differ = [i | i <- [0 .. compared - 1], fmap key (at stock i) /= fmap key (at owned i)]
  pure $ object
    [ "pair" .= pair
    , "transfers" .= object ["stock" .= length stock, "owned" .= length owned]
    , "endpoints" .= Object (KM.fromList (map perEndpoint endpoints))
    , "compared" .= compared
    , "unfinished" .= object ["agree" .= tailsAgree, "stock" .= tailOf stockTail, "owned" .= tailOf ownedTail]
    , "interleave_equal" .= (null differ && tailsAgree)
    , "interleave_differs_at" .= differ
    , "differing_transfers" .= [object ["stock" .= describe (at stock i) i, "owned" .= describe (at owned i) i] | i <- take 16 differ]
    ]

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    imagePath : out : inputs : rest -> do
      let (chosen, pairs) = case rest of
            "--cut" : label : more -> (Just (T.pack label), more)
            _ -> (Nothing, rest)
      when (null pairs) $ die "usage: spi1-endpoints ID4_IMAGE OUT.json INPUTS [--cut LABEL] PAIR..."
      image <- B.readFile imagePath
      results <- mapM (summary image chosen inputs) pairs
      L.writeFile out (J.encode (object (["schema" .= (1 :: Int), "pairs" .= results] ++ ["cut" .= label | Just label <- [chosen]])))
      mapM_ (\result -> L.putStr (J.encode (verdict result)) >> putStrLn "") results
    _ -> die "usage: spi1-endpoints ID4_IMAGE OUT.json INPUTS [--cut LABEL] PAIR..."
  where
    verdict (Object o) = Object (KM.filterWithKey (\k _ -> k `elem` ["pair", "interleave_equal"]) o)
    verdict other = other
